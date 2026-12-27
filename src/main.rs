//! Trial window (phase 1): Persian text, a multi-line editor and a popup that never takes focus.
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Theme, TitleBar,
    button::Button,
    input::{Textarea, TextareaState},
    switch::Switch,
    tab::{Tab, TabBar},
};
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE,
    },
};

const FONT: &str = "Vazirmatn";
const SAMPLE: &str = "سلام! این متن با API هرمز و مدل scribe-v2 نوشته شد.\n\
    نیم‌فاصله: می‌خواهم، کتاب‌ها؛ عدد: ۱۲۳۴ و 1234 (داخل پرانتز).\n\
    This line is English با کمی فارسی inside it.\n\
    این یک بند بلند است تا شکستن خط در متن راست‌به‌چپ دیده شود و معلوم شود که آغاز جمله در خط اول می‌ماند و ادامه‌اش به خط بعد می‌رود.";

struct Home {
    editor: Entity<TextareaState>,
    reader: Entity<TextareaState>,
    tab: usize,
    on: bool,
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = ["خانه", "تایپ صوتی", "ترجمه", "چیدمان", "تنظیمات"];
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(TitleBar::new().child("فارسی‌یار"))
            .child(
                TabBar::new("tabs")
                    .underline()
                    .selected_index(self.tab)
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.tab = *ix;
                        cx.notify();
                    }))
                    .children(tabs.map(|t| Tab::new().label(t))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .flex_row_dir(cx)
                            .items_center()
                            .justify_between()
                            .p_3()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(cx.theme().border)
                            .child("تایپ صوتی (Ctrl+Alt+Space)")
                            .child(Switch::new("on").checked(self.on).on_click(cx.listener(
                                |this, on: &bool, _, cx| {
                                    this.on = *on;
                                    cx.notify();
                                },
                            ))),
                    )
                    .child(div().w_full().text_right().child(SAMPLE))
                    .child(
                        Textarea::new(&self.reader)
                            .readonly(true)
                            .appearance(false)
                            .h(px(110.)),
                    )
                    .child(Textarea::new(&self.editor).h(px(150.))),
            )
    }
}

struct Popup {
    clicks: usize,
}

impl Render for Popup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_center()
            .bg(cx.theme().popover)
            .child(
                Button::new("go")
                    .label(format!("ترجمه ({})", self.clicks))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clicks += 1;
                        println!("popup clicks: {}", this.clicks);
                        cx.notify();
                    })),
            )
    }
}

/// Keeps a window from being activated, so the selection in the program below it survives.
fn never_activate(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    if let RawWindowHandle::Win32(h) = handle.as_raw() {
        let hwnd = HWND(h.hwnd.get() as _);
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
        }
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            LayoutDirection::Rtl.set_global(cx);
            Theme::sync_system_appearance(None, cx);
            Theme::update(cx, |t| {
                t.font_family = FONT.into();
                t.background = transparent_black();
            });

            let main = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(820.), px(620.)), cx)),
                window_background: WindowBackgroundAppearance::MicaBackdrop,
                focus: false,
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(main, cx, |window, cx| {
                let editor = cx.new(|cx| TextareaState::new(window, cx).default_value(SAMPLE));
                let reader = cx.new(|cx| TextareaState::new(window, cx).default_value(SAMPLE));
                cx.new(|_| Home {
                    editor,
                    reader,
                    tab: 0,
                    on: true,
                })
            })
            .detach_and_log_err(cx);

            let popup = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(40.), px(40.)),
                    size(px(200.), px(48.)),
                ))),
                titlebar: None,
                kind: WindowKind::PopUp,
                focus: false,
                ..Default::default()
            };
            gpui_kit::open_window(popup, cx, |window, cx| {
                never_activate(window);
                cx.new(|_| Popup { clicks: 0 })
            })
            .detach_and_log_err(cx);
        });
}
