//! Small windows without a frame that stay above all others.
use std::time::Duration;

use farsiyar::screen::{Monitor, mouse};
use farsiyar::win;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_NCRENDERING_POLICY,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Takes the focus
    Focused,
    /// Covers a whole monitor and takes the focus
    Cover,
    /// Can be clicked, but the program below keeps the focus and its selection
    Passive,
    /// Only seen: clicks go to the window below
    Seen,
}

pub fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as _)),
        _ => None,
    }
}

/// The place of a popup of this size at the mouse, moved from it by `dx` and `dy` units.
pub fn at_mouse(size: Size<Pixels>, dx: f32, dy: f32) -> RECT {
    let (at, monitor) = (mouse(), Monitor::at(mouse()));
    let (width, height) = (monitor.pixels(size.width), monitor.pixels(size.height));
    let (x, y) = (at.x + monitor.pixels(dx), at.y + monitor.pixels(dy));
    monitor.fit(x, y, width, height)
}

/// Opens a popup in this place, given in pixels of the screen.
pub fn open<V: Render>(
    cx: &mut App,
    place: RECT,
    kind: Kind,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<Result<AnyWindowHandle>> {
    let options = WindowOptions {
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: false,
        is_resizable: false,
        window_background: if kind == Kind::Seen {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        ..Default::default()
    };
    let window = gpui_kit::open_window(options, cx, build);
    // Windows calls the window back while it moves, so the app must be free: not inside an update
    cx.spawn(async move |cx| {
        let window = window.await?.0;
        let Some(hwnd) = window.update(cx, |_, window, _| hwnd(window))? else {
            return Ok(window);
        };
        unsafe {
            let extra = match kind {
                Kind::Focused | Kind::Cover => WINDOW_EX_STYLE(0),
                Kind::Passive => WS_EX_NOACTIVATE,
                Kind::Seen => WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            };
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | extra.0 as isize);
            if matches!(kind, Kind::Focused | Kind::Passive) {
                // GPUI turns the border of a popup off
                for (name, value) in [
                    (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32),
                    (DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT),
                ] {
                    _ = DwmSetWindowAttribute(hwnd, name, &raw const value as _, 4);
                }
            }
            if kind == Kind::Seen {
                // no shadow and corners of a window around the shape drawn in it
                let policy = DWMNCRP_DISABLED.0;
                _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_NCRENDERING_POLICY,
                    &raw const policy as _,
                    4,
                );
            }
            // first to the monitor, which may have another scale and resize the window
            move_to(hwnd, place, SWP_NOSIZE);
            move_to(hwnd, place, SWP_SHOWWINDOW);
        }
        if matches!(kind, Kind::Focused | Kind::Cover) {
            win::set_foreground(hwnd.0 as isize);
        }
        Ok(window)
    })
}

/// The visible part of the window: Windows adds a border that is not seen.
fn visible(hwnd: HWND) -> RECT {
    let (mut size, mut corner) = (RECT::default(), POINT::default());
    unsafe {
        _ = GetClientRect(hwnd, &mut size);
        _ = ClientToScreen(hwnd, &mut corner);
    }
    RECT {
        left: corner.x,
        top: corner.y,
        right: corner.x + size.right,
        bottom: corner.y + size.bottom,
    }
}

/// Moves the visible part of the window to this place.
fn move_to(hwnd: HWND, mut r: RECT, flags: SET_WINDOW_POS_FLAGS) {
    let (mut whole, seen) = (RECT::default(), visible(hwnd));
    if unsafe { GetWindowRect(hwnd, &mut whole) }.is_ok() {
        r.left -= seen.left - whole.left;
        r.top -= seen.top - whole.top;
        r.right += whole.right - seen.right;
        r.bottom += whole.bottom - seen.bottom;
    }
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let flags = flags | SWP_NOACTIVATE;
    let top = Some(HWND_TOPMOST);
    unsafe { _ = SetWindowPos(hwnd, top, r.left, r.top, width, height, flags) };
}

/// Gives a popup this height and keeps it inside the screen.
pub fn set_height(window: &Window, height: Pixels, cx: &App) {
    let pixels = |units: Pixels| (f32::from(units) * window.scale_factor()).ceil() as i32;
    let (height, Some(hwnd)) = (pixels(height), hwnd(window)) else {
        return;
    };
    if pixels(window.viewport_size().height) == height {
        return;
    }
    cx.spawn(async move |_| {
        let r = visible(hwnd);
        let middle = POINT {
            x: (r.left + r.right) / 2,
            y: r.top,
        };
        let place = Monitor::at(middle).fit(r.left, r.top, r.right - r.left, height);
        move_to(hwnd, place, Default::default());
    })
    .detach();
}

pub fn close(window: AnyWindowHandle, cx: &mut App) {
    _ = window.update(cx, |_, window, _| window.remove_window());
}

struct Toast(&'static str);

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .child(self.0)
    }
}

/// A word at the mouse for a moment, such as "copied".
pub fn toast(cx: &mut App, text: &'static str) {
    let place = at_mouse(size(px(120.), px(34.)), 12., 18.);
    let window = open(cx, place, Kind::Passive, move |_, cx| {
        cx.new(|_| Toast(text))
    });
    cx.spawn(async move |cx| {
        let window = window.await?;
        cx.background_executor()
            .timer(Duration::from_millis(1500))
            .await;
        cx.update(|cx| close(window, cx));
        Result::<()>::Ok(())
    })
    .detach_and_log_err(cx);
}
