//! The mouse, the monitors and pictures of the screen. All positions are real pixels.
use std::io::Cursor;
use std::sync::LazyLock;

use image::{ImageFormat, RgbaImage, imageops};
use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

pub fn mouse() -> POINT {
    let mut at = POINT::default();
    unsafe { _ = GetCursorPos(&mut at) };
    at
}

/// False over what is dragged or clicked rather than selected: the arrow, hand, move and resize
/// cursors.
pub fn mouse_over_text() -> bool {
    static OTHERS: LazyLock<Vec<isize>> = LazyLock::new(|| {
        let names = [
            IDC_ARROW,
            IDC_HAND,
            IDC_SIZEALL,
            IDC_SIZENWSE,
            IDC_SIZENESW,
            IDC_SIZEWE,
            IDC_SIZENS,
        ];
        let load = |name| unsafe { LoadCursorW(None, name) };
        names
            .into_iter()
            .filter_map(|name| Some(load(name).ok()?.0 as isize))
            .collect()
    });
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe { _ = GetCursorInfo(&mut info) };
    !OTHERS.contains(&(info.hCursor.0 as isize))
}

#[derive(Clone, Copy)]
pub struct Monitor {
    pub whole: RECT,
    /// Without the taskbar
    pub work: RECT,
    /// 1.0 at 100 %
    pub scale: f32,
}

impl Monitor {
    fn of(handle: HMONITOR) -> Self {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi, mut y) = (96, 96);
        unsafe {
            _ = GetMonitorInfoW(handle, &mut info);
            _ = GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
        }
        Monitor {
            whole: info.rcMonitor,
            work: info.rcWork,
            scale: dpi as f32 / 96.,
        }
    }

    pub fn at(point: POINT) -> Self {
        Self::of(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
    }

    pub fn all() -> Vec<Self> {
        unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
            unsafe { &mut *(list.0 as *mut Vec<Monitor>) }.push(Monitor::of(m));
            true.into()
        }
        let mut list: Vec<Monitor> = vec![];
        let to = LPARAM(&raw mut list as isize);
        unsafe { _ = EnumDisplayMonitors(None, None, Some(add), to) };
        list
    }

    /// Units of the interface as pixels of this monitor.
    pub fn pixels(&self, units: impl Into<f32>) -> i32 {
        (units.into() * self.scale).round() as i32
    }

    /// A rectangle at this corner, moved so that it is inside the work area.
    pub fn fit(&self, x: i32, y: i32, width: i32, height: i32) -> RECT {
        let left = x.min(self.work.right - width).max(self.work.left);
        let top = y.min(self.work.bottom - height).max(self.work.top);
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

/// A picture of a part of the screen, with the colours in the order blue, green, red, as GPUI wants.
pub fn capture(area: RECT) -> Option<RgbaImage> {
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    let mut pixels = vec![0; (width * height * 4) as usize];
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // the first row is the top one
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(memory, bitmap.into());
        let (x, y) = (area.left, area.top);
        let from = Some(screen);
        let copied = BitBlt(memory, 0, 0, width, height, from, x, y, SRCCOPY).is_ok();
        SelectObject(memory, old);
        let to = Some(pixels.as_mut_ptr().cast());
        let mut info = info;
        let rows = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            to,
            &mut info,
            DIB_RGB_COLORS,
        );
        _ = DeleteObject(bitmap.into());
        _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        if !copied || rows == 0 {
            return None;
        }
    }
    pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|pixel| pixel[3] = 255);
    RgbaImage::from_raw(width as u32, height as u32, pixels)
}

/// A part of a captured picture as a PNG file.
pub fn crop_png(shot: &RgbaImage, x: u32, y: u32, width: u32, height: u32) -> Option<Vec<u8>> {
    let mut part = imageops::crop_imm(shot, x, y, width, height).to_image();
    part.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    let mut png = Cursor::new(vec![]);
    part.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_stays_inside_the_work_area() {
        let work = RECT {
            left: -1440,
            top: 0,
            right: 0,
            bottom: 860,
        };
        let monitor = Monitor {
            whole: work,
            work,
            scale: 1.,
        };
        let corner = |x, y, w, h| {
            let r = monitor.fit(x, y, w, h);
            (r.left, r.top, r.right, r.bottom)
        };
        assert_eq!(corner(-700, 100, 50, 20), (-700, 100, -650, 120));
        assert_eq!(corner(-10, 850, 50, 20), (-50, 840, 0, 860));
        assert_eq!(corner(-2000, -5, 50, 2000), (-1440, 0, -1390, 2000));
    }

    #[test]
    fn a_crop_has_the_right_place_and_colours() {
        let mut shot = RgbaImage::new(4, 4);
        shot.put_pixel(2, 1, image::Rgba([10, 20, 30, 255])); // blue 10, red 30
        let png = crop_png(&shot, 2, 1, 2, 2).unwrap();
        let part = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(part.dimensions(), (2, 2));
        assert_eq!(part.get_pixel(0, 0).0, [30, 20, 10, 255]);
    }
}
