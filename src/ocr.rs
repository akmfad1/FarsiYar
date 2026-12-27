//! Reading text from the screen: a frozen, dimmed picture of every monitor to draw a box on.
use std::sync::Arc;

use farsiyar::screen::{Monitor, capture, crop_png, mouse};
use gpui_kit::*;
use image::{Frame, RgbaImage};

use crate::popup::{self, Kind};
use crate::{FarsiYar, cfg, notify, translator};

pub fn start(cx: &mut App) {
    if cfg(cx).api_key.is_empty() {
        notify(cx, "برای OCR کلید API لازم است.");
        return;
    }
    close(cx);
    let at = mouse();
    // all pictures first, so that none shows the window of another; the monitor of the mouse comes
    // last and gets the focus
    let mut shots: Vec<_> = Monitor::all()
        .into_iter()
        .filter_map(|m| Some((m.whole, capture(m.whole)?)))
        .collect();
    shots.sort_by_key(|(r, _)| {
        (r.left..r.right).contains(&at.x) && (r.top..r.bottom).contains(&at.y)
    });
    if shots.is_empty() {
        notify(cx, "از صفحه عکس گرفته نشد.");
        return;
    }
    cx.spawn(async move |cx| {
        for (place, shot) in shots {
            let window = cx.update(|cx| {
                popup::open(cx, place, Kind::Cover, |window, cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    cx.new(|_| Overlay {
                        picture: Arc::new(RenderImage::new(vec![Frame::new(shot.clone())])),
                        shot,
                        from: None,
                        area: Bounds::default(),
                        focus,
                    })
                })
            });
            let window = window.await?;
            cx.update(|cx| cx.global_mut::<FarsiYar>().overlays.push(window));
        }
        Result::<()>::Ok(())
    })
    .detach_and_log_err(cx);
}

fn close(cx: &mut App) {
    for window in std::mem::take(&mut cx.global_mut::<FarsiYar>().overlays) {
        popup::close(window, cx);
    }
}

struct Overlay {
    shot: RgbaImage,
    picture: Arc<RenderImage>,
    /// Where the button went down
    from: Option<Point<Pixels>>,
    area: Bounds<Pixels>,
    focus: FocusHandle,
}

impl Overlay {
    fn drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(from) = self.from {
            let to = event.position;
            self.area = Bounds::from_corners(from.min(&to), from.max(&to));
            cx.notify();
        }
    }

    fn done(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.area.size;
        if self.from.take().is_none() || size.width <= px(4.) || size.height <= px(4.) {
            return;
        }
        let scale = self.shot.width() as f32 / f32::from(window.viewport_size().width);
        let pixels = |units: Pixels| (f32::from(units).max(0.) * scale).round() as u32;
        let Bounds { origin, size } = self.area;
        let (x, y) = (pixels(origin.x), pixels(origin.y));
        let png = crop_png(&self.shot, x, y, pixels(size.width), pixels(size.height));
        cx.defer(move |cx| {
            close(cx);
            match png {
                Some(png) => translator::open_image(png, cx),
                None => notify(cx, "از صفحه عکس گرفته نشد."),
            }
        });
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let whole = window.viewport_size();
        let picture = || {
            img(self.picture.clone())
                .absolute()
                .w(whole.width)
                .h(whole.height)
        };
        let Bounds { origin, size } = self.area;
        let cancel = |_: &MouseDownEvent, _: &mut Window, cx: &mut App| cx.defer(close);
        div()
            .size_full()
            .relative()
            .cursor_crosshair()
            .track_focus(&self.focus)
            .on_key_down(|event, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.defer(close);
                }
            })
            .on_mouse_down(MouseButton::Right, cancel)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.from = Some(event.position);
                    this.area = Bounds::default();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::done))
            .child(picture().top_0().left_0())
            .child(div().absolute().inset_0().bg(black().opacity(0.47)))
            .children((!self.area.is_empty()).then(|| {
                // the box shows the picture as it was
                div()
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .w(size.width)
                    .h(size.height)
                    .overflow_hidden()
                    .child(picture().left(-origin.x).top(-origin.y))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .border_2()
                            .border_color(rgb(0x2E9E8F)),
                    )
            }))
            .child(
                div()
                    .absolute()
                    .top(px(28.))
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_6()
                            .py_2()
                            .rounded_full()
                            .bg(rgba(0x1C1C20E6))
                            .text_color(white())
                            .text_sm()
                            .child("برای خواندن متن، دور آن کادر بکشید  ·  Esc برای لغو"),
                    ),
            )
    }
}
