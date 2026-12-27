//! Small toolbar at the mouse after text is selected with it (drag or double-click). It never takes
//! the focus, so the selection stays in the other program until a button copies it.
use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use farsiyar::hotkeys::Mouse;
use farsiyar::screen::{Monitor, mouse, mouse_over_text};
use farsiyar::win;
use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::*;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::popup::{self, Kind};
use crate::{FarsiYar, cfg, on_ui, run_action};

/// Pixels the mouse must move with the button down to count as a selection
const DRAG: i32 = 10;
/// The window of the open bar, 0 if there is none; the hook thread reads it at every click and key.
static SHOWN: AtomicIsize = AtomicIsize::new(0);

/// Finds selections in the clicks of the left button.
#[derive(Default)]
struct Clicks {
    /// Where the button went down, and whether it was over text
    down: Cell<Option<(i32, i32, bool)>>,
    /// The last release and the number of clicks in a row
    up: Cell<Option<(i32, i32, Instant, u32)>>,
}

impl Clicks {
    /// The button was released: is something selected now?
    fn release(&self, x: i32, y: i32, over_text: bool, double_click: Duration) -> bool {
        let Some((from_x, from_y, from_text)) = self.down.take() else {
            return false;
        };
        let (dragged, now) = (
            (x - from_x).abs() + (y - from_y).abs() >= DRAG,
            Instant::now(),
        );
        // double and triple click (word, line or paragraph); a drag starts a new count
        let clicks = match self.up.get() {
            Some((last_x, last_y, time, clicks))
                if !dragged
                    && now - time < double_click
                    && (x - last_x).abs() + (y - last_y).abs() < 6 =>
            {
                clicks + 1
            }
            _ => 1,
        };
        self.up.set(Some((x, y, now, clicks)));
        // a drag may start beside the text (arrow) or on a link (hand) and still end over text
        (from_text || dragged && over_text) && (dragged || clicks >= 2)
    }
}

/// The part for the hook thread: gets every click.
pub fn watcher() -> impl Fn(Mouse, i32, i32) {
    let clicks = Clicks::default();
    let double_click = Duration::from_millis(unsafe { GetDoubleClickTime() }.into());
    move |event, x, y| match event {
        Mouse::LeftUp => {
            if clicks.release(x, y, mouse_over_text(), double_click) {
                on_ui(open);
            }
        }
        Mouse::LeftDown | Mouse::Down => {
            let shown = SHOWN.load(Relaxed);
            if shown != 0 {
                let mut r = RECT::default();
                unsafe { _ = GetWindowRect(HWND(shown as _), &mut r) };
                if !((r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)) {
                    on_ui(close);
                }
            }
            if event == Mouse::LeftDown {
                clicks.down.set(Some((x, y, mouse_over_text())));
            }
        }
    }
}

/// A key went down: typing over the selection, so the bar is no longer wanted.
pub fn on_key() {
    if SHOWN.load(Relaxed) != 0 {
        on_ui(close);
    }
}

fn open(cx: &mut App) {
    if !cfg(cx).selection_bar
        || cx.global::<FarsiYar>().paused
        || win::foreground().process == std::process::id()
    {
        return; // the last: a selection in our own windows
    }
    close(cx);
    let bar = size(px(262.), px(38.));
    let mut place = popup::at_mouse(bar, 8., 14.);
    let (at, height) = (mouse(), place.bottom - place.top);
    if place.top <= at.y {
        // no room below the mouse
        let above = at.y - height - 10;
        place = Monitor::at(at).fit(place.left, above, place.right - place.left, height);
    }
    let window = popup::open(cx, place, Kind::Passive, |window, cx| {
        SHOWN.store(popup::hwnd(window).map_or(0, |h| h.0 as isize), Relaxed);
        cx.new(|_| SelectionBar)
    });
    cx.spawn(async move |cx| {
        let window = window.await?;
        cx.update(|cx| {
            if let Some(old) = cx.global_mut::<FarsiYar>().bar.replace(window) {
                popup::close(old, cx);
            }
        });
        cx.background_executor().timer(Duration::from_secs(5)).await;
        cx.update(|cx| {
            if cx.global::<FarsiYar>().bar == Some(window) {
                close(cx);
            }
        });
        Result::<()>::Ok(())
    })
    .detach_and_log_err(cx);
}

fn close(cx: &mut App) {
    if let Some(bar) = cx.global_mut::<FarsiYar>().bar.take() {
        SHOWN.store(0, Relaxed);
        popup::close(bar, cx);
    }
}

struct SelectionBar;

impl Render for SelectionBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |icon, title, action: &'static str| {
            Button::new(action)
                .ghost()
                .small()
                .flex_1()
                .icon(icon)
                .label(title)
                .on_click(move |_, _, cx| {
                    cx.defer(close);
                    run_action(action, &cx.global::<FarsiYar>().services);
                })
        };
        div()
            .size_full()
            .flex()
            .flex_row_dir(cx)
            .items_center()
            .px_1()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .child(button(IconName::Languages, "ترجمه", "translate"))
            .child(button(IconName::Pencil, "ویرایش", "text_menu"))
            .child(button(IconName::Volume2, "خواندن", "speak"))
    }
}

#[cfg(test)]
mod tests {
    use super::Clicks;
    use std::time::Duration;

    #[test]
    fn a_drag_or_a_double_click_over_text_is_a_selection() {
        let (clicks, second) = (Clicks::default(), Duration::from_secs(1));
        let click = |from: (i32, i32, bool), to: (i32, i32, bool)| {
            clicks.down.set(Some(from));
            clicks.release(to.0, to.1, to.2, second)
        };
        assert!(click((0, 0, true), (50, 0, true))); // drag
        assert!(!click((300, 0, true), (300, 0, true))); // one click
        assert!(click((301, 0, true), (301, 0, true))); // the second one
        assert!(click((301, 0, true), (301, 0, true))); // the third one
        assert!(!click((9, 9, false), (9, 9, false)));
        assert!(!click((9, 9, false), (9, 9, false))); // double click on an icon
        assert!(click((9, 9, false), (90, 9, true))); // from the margin into the text
        assert!(!click((9, 9, false), (90, 9, false))); // a window is moved
        assert!(!clicks.release(0, 0, true, second)); // the button went down before we ran
    }
}
