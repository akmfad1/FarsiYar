//! Voice typing: record on the hotkey, transcribe, paste, keep the last texts.
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use farsiyar::audio::{Level, Recorder, SAMPLE_RATE, beep, to_wav};
use farsiyar::config::{Config, Store};
use farsiyar::dates::persian_digits;
use farsiyar::screen::{Monitor, mouse};
use farsiyar::{api, win};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::*;

use crate::popup::{self, Kind};
use crate::settings::paragraph;
use crate::{FarsiYar, cfg, notify, on_ui, open_window};

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Idle,
    Recording,
    Busy,
    Error,
}

impl State {
    pub fn text(self) -> &'static str {
        match self {
            State::Idle => "آماده",
            State::Recording => "در حال ضبط…",
            State::Busy => "در حال تبدیل…",
            State::Error => "خطا",
        }
    }
}

/// `toggle` and `cancel` block (a Bluetooth microphone needs about a second to open), so they are
/// called on a thread of their own.
pub struct Dictation {
    store: Arc<Store>,
    /// Locked while a recording starts or stops
    recorder: Mutex<Option<Recorder>>,
    /// The state and when it began
    state: Mutex<(State, Instant)>,
    level: Arc<Level>,
}

impl Dictation {
    pub fn new(store: Arc<Store>) -> Self {
        Dictation {
            store,
            recorder: Mutex::new(None),
            state: Mutex::new((State::Idle, Instant::now())),
            level: Default::default(),
        }
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().0
    }

    fn since(&self) -> Instant {
        self.state.lock().unwrap().1
    }

    fn set_state(&self, state: State) {
        *self.state.lock().unwrap() = (state, Instant::now());
        on_ui(state_changed);
    }

    /// Changes the state only if it is `from` now.
    fn change(&self, from: State, to: State) -> bool {
        let found = self.state() == from;
        if found {
            self.set_state(to);
        }
        found
    }

    /// Shows "busy" while `work` runs, unless a recording is going on.
    pub fn busy_while<T>(&self, work: impl FnOnce() -> T) -> T {
        let shown = self.change(State::Idle, State::Busy);
        let result = work();
        if shown {
            self.change(State::Busy, State::Idle);
        }
        result
    }

    fn beep(&self, frequency: u32, ms: u32) {
        if self.store.get().beep {
            beep(frequency, ms);
        }
    }

    pub fn toggle(&self) {
        let mut recorder = self.recorder.lock().unwrap();
        let cfg = self.store.get().clone();
        match self.state() {
            State::Busy => {}
            State::Recording => {
                self.set_state(State::Busy);
                let samples = recorder.take().map(Recorder::stop).unwrap_or_default();
                drop(recorder);
                self.beep(600, 120);
                match write(&cfg, &samples) {
                    Ok(()) => self.set_state(State::Idle),
                    Err(e) => self.fail(&e),
                }
            }
            _ if cfg.api_key.is_empty() => on_ui(|cx| open_window(cx, Some("عمومی"))),
            _ => match Recorder::start(&cfg.microphone, self.level.clone()) {
                Ok(started) => {
                    *recorder = Some(started);
                    self.set_state(State::Recording);
                    self.beep(1000, 120);
                }
                Err(e) => self.fail(&format!("میکروفون باز نشد: {e}")),
            },
        }
    }

    pub fn cancel(&self) {
        let mut recorder = self.recorder.lock().unwrap();
        if self.state() == State::Recording {
            recorder.take().map(Recorder::stop);
            self.set_state(State::Idle);
            self.beep(400, 150);
        }
    }

    fn fail(&self, message: &str) {
        self.set_state(State::Error);
        self.beep(300, 400);
        let message: String = message.chars().take(200).collect();
        on_ui(move |cx| notify(cx, &format!("خطا: {message}")));
    }
}

/// Writes the recorded speech where the cursor is.
fn write(cfg: &Config, samples: &[i16]) -> Result<(), String> {
    if samples.len() < SAMPLE_RATE as usize / 2 {
        return Ok(()); // the hotkey was only touched
    }
    let text = api::to_persian_script(cfg, api::transcribe(cfg, &to_wav(samples))?);
    if text.is_empty() {
        return Ok(());
    }
    let entry = [("text".into(), text.clone().into())];
    on_ui(|cx| {
        let added = cx
            .global_mut::<FarsiYar>()
            .dictated
            .add(entry.into_iter().collect());
        if let Err(e) = added {
            notify(cx, &format!("متن در فهرست ذخیره نشد: {e}"));
        }
        cx.refresh_windows();
    });
    thread::sleep(Duration::from_millis(150));
    win::paste_text(&(text + " "), false).map_err(|e| e.to_string())
}

/// Shows the new state everywhere.
fn state_changed(cx: &mut App) {
    let app = cx.global::<FarsiYar>();
    let (services, shown) = (app.services.clone(), app.indicator);
    let (state, since) = *services.dictation.state.lock().unwrap();
    app.tray.show_state(state);
    crate::register_cancel(cx, state == State::Recording);
    if matches!(state, State::Recording | State::Busy) && !shown && cfg(cx).indicator {
        show_indicator(cx);
    }
    // an error is shown for a moment, and a recording ends by itself
    let end = match state {
        State::Recording => Duration::from_secs(cfg(cx).max_seconds.into()),
        State::Error => Duration::from_secs(4),
        _ => Duration::ZERO,
    };
    if !end.is_zero() {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(end).await;
            if services.dictation.since() != since {
                return;
            }
            if state == State::Error {
                services.dictation.set_state(State::Idle);
            } else {
                thread::spawn(move || services.dictation.toggle());
            }
        })
        .detach();
    }
    cx.refresh_windows();
}

/// The pill at the bottom of the screen while recording or transcribing.
struct Indicator {
    wave: Wave,
}

/// How loud the last moments were, 0 to 1, the newest first. Relative to the loudest of them, since
/// speech is 20 dB quieter with some microphones.
struct Wave {
    bars: [f32; 12],
    loudest: f32,
}

impl Wave {
    /// The loudest sound is never taken to be quieter (dB), so that noise alone stays low.
    const QUIET: f32 = -45.;
    /// The dB between the lowest and the highest bar
    const RANGE: f32 = 28.;

    fn new() -> Self {
        Wave {
            bars: [0.; 12],
            loudest: Self::QUIET,
        }
    }

    fn push(&mut self, level: f32) {
        let db = 20. * level.max(1e-5).log10();
        // falls 3 dB in a second: one loud sound does not flatten the speech after it for long
        self.loudest = (self.loudest - 0.15).max(db).max(Self::QUIET);
        self.bars.rotate_right(1);
        self.bars[0] = (1. + (db - self.loudest) / Self::RANGE).max(0.);
    }
}

const PILL: Size<Pixels> = size(px(300.), px(46.));

fn show_indicator(cx: &mut App) {
    cx.global_mut::<FarsiYar>().indicator = true;
    let monitor = Monitor::at(mouse());
    let (width, height) = (monitor.pixels(PILL.width), monitor.pixels(PILL.height));
    let place = monitor.fit(
        (monitor.work.left + monitor.work.right - width) / 2,
        monitor.work.bottom - height - monitor.pixels(px(48.)),
        width,
        height,
    );
    let indicator = cx.new(|_| Indicator { wave: Wave::new() });
    let view = indicator.clone();
    let window = popup::open(cx, place, Kind::Seen, |_, _| view);
    cx.spawn(async move |cx| {
        let window = window.await;
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(50)) // a chunk of the recorder
                .await;
            let shown = cx.update(|cx| {
                let dictation = &cx.global::<FarsiYar>().services.dictation;
                let (state, level) = (dictation.state(), dictation.level.get());
                indicator.update(cx, |indicator, _| indicator.wave.push(level));
                let shown = matches!(state, State::Recording | State::Busy);
                if let Ok(window) = &window {
                    _ = window.update(cx, |_, window, _| {
                        if shown {
                            window.refresh();
                        } else {
                            window.remove_window();
                        }
                    });
                }
                cx.global_mut::<FarsiYar>().indicator = shown;
                shown
            });
            if !shown {
                break;
            }
        }
    })
    .detach();
}

impl Render for Indicator {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dictation = &cx.global::<FarsiYar>().services.dictation;
        let recording = dictation.state() == State::Recording;
        let time = dictation.since().elapsed();
        let pulse = 0.55 + 0.45 * ((time.as_secs_f32() * 1.6) % 2. - 1.).abs();
        let color = if recording { 0xE5484D } else { 0xF5A524 };
        let row = div()
            .size_full()
            .flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_3()
            .px(px(17.))
            .rounded_full()
            .bg(rgba(0x1C1C20EB))
            .text_color(white())
            .text_sm()
            .child(
                div()
                    .size(px(14.))
                    .rounded_full()
                    .bg(Hsla::from(rgb(color)).opacity(pulse)),
            );
        if !recording {
            return row.child(State::Busy.text());
        }
        let seconds = time.as_secs();
        let clock = persian_digits(format!("{}:{:02}", seconds / 60, seconds % 60));
        let bars = self.wave.bars.map(|level| {
            div()
                .w(px(3.))
                .h(px(3. + 21. * level))
                .rounded(px(1.5))
                .bg(white().opacity(0.8))
        });
        row.child(clock)
            .child("·")
            .child(paragraph("Esc برای لغو", cx).text_color(white()))
            .child(div().flex_1())
            .child(div().flex().items_center().gap(px(3.)).children(bars))
    }
}

#[cfg(test)]
mod tests {
    use super::Wave;

    /// The highest and the newest bar after these loudnesses in dB.
    fn wave(sounds: &[f32]) -> (f32, f32) {
        let mut wave = Wave::new();
        for db in sounds {
            wave.push(10f32.powf(db / 20.));
        }
        (wave.bars.into_iter().fold(0., f32::max), wave.bars[0])
    }

    #[test]
    fn the_bars_follow_quiet_and_loud_microphones() {
        for speech in [-45., -15.] {
            let (high, low) = wave(&[speech, speech - 14.]);
            assert!(
                high > 0.99 && (0.4..0.6).contains(&low),
                "{speech}: {high} {low}"
            );
        }
        assert_eq!(wave(&[-100., -100.]), (0., 0.)); // silence
        // a beep, then quiet speech for five seconds
        let speech = [[-10.].as_slice(), &[-40.; 100]].concat();
        assert!(wave(&speech).1 > 0.4);
    }
}
