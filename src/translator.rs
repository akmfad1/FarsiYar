//! Translation, rewriting and reading aloud of the selected text, and the popup with the result.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;

use farsiyar::config::Config;
use farsiyar::screen::{Monitor, mouse};
use farsiyar::translate::{self, TARGET_LANGS, Translation, is_rtl, target_for, translate};
use farsiyar::{api, audio, win};
use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::popup::{self, Kind, toast};
use crate::settings::{icon_button, paragraph};
use crate::tray::Item;
use crate::{FarsiYar, cfg, notify, on_ui, show_menu};

// ---------- the selected text ----------

/// The selected text and the window it is in go to `then` on the UI thread. Blocks on the clipboard.
pub fn with_selection(then: impl FnOnce(&mut App, isize, String) + Send + 'static) {
    let window = win::foreground().hwnd.0 as isize;
    let text = win::copy_selection().trim().to_string();
    on_ui(move |cx| {
        if text.is_empty() {
            notify(cx, "متنی انتخاب نشده است.");
        } else {
            then(cx, window, text);
        }
    });
}

/// Puts what `job` makes of the text in its place.
fn replace(
    cx: &mut App,
    window: isize,
    job: impl FnOnce(&Config) -> Result<String, String> + Send + 'static,
) {
    let cfg = cfg(cx).clone();
    thread::spawn(move || {
        let done = job(&cfg).and_then(|text| {
            if text.is_empty() {
                return Ok(());
            }
            win::paste_into(window, &text).map_err(|e| e.to_string())
        });
        if let Err(e) = done {
            failed("انجام نشد", &e);
        }
    });
}

/// Tells the user that something went wrong; for other threads.
pub fn failed(what: &str, error: &str) {
    let error: String = error.chars().take(150).collect();
    let message = format!("{what}: {error}");
    on_ui(move |cx| notify(cx, &message));
}

pub fn translate_replace(cx: &mut App, window: isize, text: String) {
    replace(cx, window, move |cfg| {
        let done = translate(cfg, &text, target_for(cfg, is_rtl(&text)))?;
        let result = done.text.clone();
        on_ui(move |cx| remember(cx, &done));
        Ok(result)
    });
}

/// Adds a translation to the last ones.
fn remember(cx: &mut App, done: &Translation) {
    if done.source.is_empty() || done.text.is_empty() {
        return;
    }
    let entry = [("text", &done.source), ("translation", &done.text)];
    let entry = entry.map(|(key, text)| (key.into(), text.clone().into()));
    let history = &mut cx.global_mut::<FarsiYar>().translated;
    if let Err(e) = history.add(entry.into_iter().collect()) {
        notify(cx, &format!("ترجمه در فهرست ذخیره نشد: {e}"));
    }
    cx.refresh_windows();
}

/// The menu of what can be done with the selected text.
pub fn text_menu(cx: &mut App, window: isize, text: String) {
    let mut items: Vec<_> = translate::rewrite_titles()
        .enumerate()
        .map(|(kind, title)| {
            let text = text.clone();
            Item::new(title, move |cx| {
                if cfg(cx).api_key.is_empty() {
                    notify(cx, "برای ویرایش متن کلید API لازم است.");
                    return;
                }
                toast(cx, "در حال انجام…");
                replace(cx, window, move |cfg| translate::rewrite(cfg, kind, &text));
            })
        })
        .collect();
    let again = text.clone();
    items.push(Item::Line);
    items.push(Item::new("ترجمه و جایگزینی", move |cx| {
        toast(cx, "در حال انجام…");
        translate_replace(cx, window, again);
    }));
    items.push(Item::new("خواندن با صدا", move |cx| {
        speak(cx, &text)
    }));
    show_menu(cx, items, false);
}

/// Reads the text aloud. The sound is kept, so hearing it again costs nothing.
pub fn speak(cx: &mut App, text: &str) {
    static SOUNDS: LazyLock<Mutex<HashMap<String, Arc<[u8]>>>> = LazyLock::new(Default::default);
    let text: String = text.trim().chars().take(2000).collect();
    if text.is_empty() {
        return;
    }
    let cfg = cfg(cx).clone();
    if cfg.api_key.is_empty() {
        notify(cx, "برای خواندن با صدا کلید API لازم است.");
        return;
    }
    thread::spawn(move || {
        let kept = SOUNDS.lock().unwrap().get(&text).cloned();
        let sound = kept.map_or_else(|| api::speech(&cfg, &text).map(Arc::from), Ok);
        let played = sound.and_then(|sound| {
            audio::play(&sound).map_err(|e| e.message())?;
            SOUNDS.lock().unwrap().insert(text, sound);
            Ok(())
        });
        if let Err(e) = played {
            failed("خواندن با صدا انجام نشد", &e);
        }
    });
}

// ---------- the popup ----------

const WIDTH: Pixels = px(448.);

pub fn open_text(cx: &mut App, window: isize, text: String) {
    let place = popup::at_mouse(size(WIDTH, px(150.)), 60. - f32::from(WIDTH), 14.);
    open(cx, place, move |view, window_, cx| {
        view.below = Some(window);
        view.target = target_for(&cfg(cx), is_rtl(&text)).to_string();
        view.source
            .update(cx, |source, cx| source.set_value(text, window_, cx));
        view.focus.focus(window_, cx);
        view.translate(cx);
    });
}

/// The window to type a text in.
pub fn open_empty(cx: &mut App) {
    let monitor = Monitor::at(mouse());
    let work = monitor.work;
    let width = monitor.pixels(WIDTH);
    let left = (work.left + work.right - width) / 2;
    let top = work.top + (work.bottom - work.top) / 4;
    let place = monitor.fit(left, top, width, monitor.pixels(px(300.)));
    open(cx, place, |view, window, cx| {
        view.show_source = true;
        view.source
            .update(cx, |source, cx| source.focus(window, cx));
    });
}

pub fn open_image(png: Vec<u8>, cx: &mut App) {
    let place = popup::at_mouse(size(WIDTH, px(270.)), 60. - f32::from(WIDTH), 14.);
    open(cx, place, move |view, window, cx| {
        view.image = true;
        view.show_source = true;
        view.focus.focus(window, cx);
        view.run("در حال خواندن…", cx, move |cfg| {
            translate::ocr(cfg, &png)
        });
    });
}

fn open(
    cx: &mut App,
    place: windows::Win32::Foundation::RECT,
    setup: impl FnOnce(&mut Popup, &mut Window, &mut Context<Popup>) + 'static,
) {
    if let Some(old) = cx.global_mut::<FarsiYar>().popup.take() {
        popup::close(old, cx);
    }
    let window = popup::open(cx, place, Kind::Focused, |window, cx| {
        cx.new(|cx| {
            let mut view = Popup::new(window, cx);
            setup(&mut view, window, cx);
            view
        })
    });
    cx.spawn(async move |cx| {
        let window = window.await?;
        cx.update(|cx| cx.global_mut::<FarsiYar>().popup = Some(window));
        Result::<()>::Ok(())
    })
    .detach_and_log_err(cx);
}

struct Popup {
    /// The window whose selected text is translated
    below: Option<isize>,
    /// The source was read from the screen
    image: bool,
    source: Entity<TextareaState>,
    show_source: bool,
    target: String,
    /// Shown while there is no translation: progress or an error
    message: SharedString,
    done: Option<Translation>,
    /// Number of the newest request; the answers of older ones are not shown
    request: usize,
    was_active: bool,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Popup {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("متن را بنویسید و Ctrl+Enter بزنید")
        });
        let submit = cx.subscribe(&source, |view, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { secondary, .. } if *secondary) {
                view.translate(cx);
            }
        });
        // closes when the user clicks somewhere else
        let leaving = cx.observe_window_activation(window, |view, window, _| {
            if window.is_window_active() {
                view.was_active = true;
            } else if view.was_active {
                window.remove_window();
            }
        });
        Popup {
            below: None,
            image: false,
            source,
            show_source: false,
            target: cfg(cx).target_for_other.clone(),
            message: "".into(),
            done: None,
            request: 0,
            was_active: false,
            focus: cx.focus_handle(),
            _subscriptions: [submit, leaving],
        }
    }

    fn translate(&mut self, cx: &mut Context<Self>) {
        let text = self.source.read(cx).value().trim().to_string();
        if !text.is_empty() {
            let target = self.target.clone();
            self.run("در حال ترجمه…", cx, move |cfg| {
                translate(cfg, &text, &target)
            });
        }
    }

    fn run(
        &mut self,
        message: &'static str,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Config) -> Result<Translation, String> + Send + 'static,
    ) {
        self.request += 1;
        self.message = message.into();
        self.done = None;
        let (request, cfg) = (self.request, cfg(cx).clone());
        let result = cx.background_spawn(async move { job(&cfg) });
        cx.spawn(async move |view, cx| {
            let result = result.await;
            if let Ok(done) = &result {
                cx.update(|cx| remember(cx, done));
            }
            _ = view.update_in(cx, |view, window, cx| {
                if view.request == request {
                    view.show(result, window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show(
        &mut self,
        result: Result<Translation, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(done) => {
                if self.image {
                    self.source.update(cx, |source, cx| {
                        source.set_value(done.source.clone(), window, cx)
                    });
                }
                self.target = done.target.clone();
                self.message = "ترجمه‌ای برنگشت.".into();
                self.done = Some(done);
            }
            Err(e) => {
                let e: String = e.chars().take(200).collect();
                self.message = format!("ترجمه انجام نشد: {e}").into();
            }
        }
        cx.notify();
    }

    /// The translation, if there is one.
    fn text(&self) -> Option<&str> {
        let text = self.done.as_ref()?.text.as_str();
        (!text.is_empty()).then_some(text)
    }

    fn languages(&self, cx: &mut Context<Self>) {
        let items = TARGET_LANGS.map(|(code, title, _)| {
            let view = cx.weak_entity();
            Item::checked(title, code == self.target, move |cx| {
                _ = view.update(cx, |view, cx| {
                    view.target = code.into();
                    view.translate(cx);
                    cx.notify();
                });
            })
        });
        show_menu(cx, items.into(), false);
    }
}

fn copy(text: String) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        window.remove_window();
        toast(cx, "کپی شد");
    }
}

/// Every line of the text is a paragraph.
fn lines(text: &str, cx: &App) -> Div {
    let color = cx.theme().popover_foreground;
    v_flex().children(
        text.lines()
            .map(|line| paragraph(line, cx).min_h(rems(1.25)).text_color(color)),
    )
}

impl Render for Popup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let source = self.source.read(cx).value().to_string();
        let text = self.text().map(str::to_string);
        let speaker = |id: &'static str, tip, text: String| {
            icon_button(id, IconName::Volume2, tip).on_click(move |_, _, cx| speak(cx, &text))
        };
        let language = TARGET_LANGS.iter().find(|lang| lang.0 == self.target);
        let head = h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child("ترجمه به")
            .child(
                Button::new("target")
                    .small()
                    .label(language.map_or("", |lang| lang.1))
                    .icon(IconName::ChevronDown)
                    .on_click(cx.listener(|view, _, _, cx| view.languages(cx))),
            )
            .child(
                // the empty part moves the window
                div()
                    .flex_1()
                    .h(px(24.))
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .children(self.done.as_ref().map(|done| done.engine)),
            )
            .child(
                icon_button("close", IconName::X, "بستن")
                    .on_click(|_, window, _| window.remove_window()),
            );
        let source_row = h_flex()
            .flex_row_dir(cx)
            .child(
                Button::new("source")
                    .ghost()
                    .small()
                    .label("متن اصلی")
                    .icon(if self.show_source {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronLeft
                    })
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.show_source = !view.show_source;
                        cx.notify();
                    })),
            )
            .child(speaker(
                "speak-source",
                "خواندن متن اصلی با صدا",
                source.clone(),
            ));
        let result = div()
            .id("result")
            .max_h(px(320.))
            .overflow_y_scroll()
            .text_base()
            .child(lines(text.as_deref().unwrap_or(&self.message), cx));
        let dictionary = self.done.as_ref().and_then(|done| {
            let meanings = done.meanings.iter().map(|(part, items)| {
                let comma = if is_rtl(&items.concat()) { "، " } else { ", " };
                h_flex()
                    .items_start()
                    .gap_1()
                    .flex_row_dir(cx)
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::BOLD)
                            .child(format!("{part}:")),
                    )
                    .child(lines(&items.join(comma), cx).flex_1().min_w_0())
            });
            let example = done.example.as_ref().map(|(from, to)| {
                v_flex()
                    .mt_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(lines(from, cx))
                    .child(lines(to, cx))
            });
            (!done.meanings.is_empty() || example.is_some())
                .then(|| v_flex().gap_1().children(meanings).children(example))
        });
        let below = self.below;
        let button = |title: &'static str| Button::new(title).small().label(title);
        let foot = h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                button("کپی ترجمه")
                    .disabled(text.is_none())
                    .on_click(copy(text.clone().unwrap_or_default())),
            )
            .when(self.image, |this| {
                this.child(button("کپی متن اصلی").on_click(copy(source)))
            })
            .children(below.map(|below| {
                let text = text.clone().unwrap_or_default();
                button("جایگزینی در متن")
                    .disabled(text.is_empty())
                    .on_click(move |_, window, cx| {
                        window.remove_window();
                        let text = text.clone();
                        replace(cx, below, |_| Ok(text));
                    })
            }))
            .child(div().flex_1())
            .child(speaker(
                "speak",
                "خواندن ترجمه با صدا",
                text.unwrap_or_default(),
            ));
        // the window is as high as its content
        let fit = canvas(
            |bounds, window, cx| popup::set_height(window, bounds.size.height, cx),
            |_, _, _, _| {},
        );
        let content = v_flex()
            .relative()
            .w_full()
            .p_4()
            .gap_2()
            .child(fit.absolute().inset_0())
            .child(head)
            .child(source_row)
            .when(self.show_source, |this| {
                this.child(Textarea::new(&self.source).h(px(100.)))
            })
            .child(result)
            .children(dictionary)
            .child(foot);
        div()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .track_focus(&self.focus)
            .capture_key_down(|event, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(content)
    }
}
