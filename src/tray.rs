//! The icon next to the clock: its menu and notifications.
use std::sync::LazyLock;

use gpui_kit::App;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCSTR, PCWSTR, w};

const CLICKED: u32 = WM_APP;
/// Explorer sends it to all windows when it starts again and has lost the icons.
static TASKBAR_CREATED: LazyLock<u32> =
    LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });

/// Title, check mark and action; None is a separator.
pub type Item = Option<(&'static str, bool, fn(&mut App))>;

/// Belongs to the thread that made it, which must run a message loop.
#[derive(Clone, Copy)]
pub struct Tray(HWND);

impl Tray {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: instance(),
                lpszClassName: w!("FarsiYarTray"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.lpszClassName,
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(class.hInstance),
                None,
            )?;
            let tray = Tray(hwnd);
            tray.send(NIM_ADD, tray.icon());
            Ok(tray)
        }
    }

    fn icon(self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: CLICKED,
            ..Default::default()
        };
        copy("فارسی‌یار: آماده", &mut data.szTip);
        unsafe {
            let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
            let number = PCWSTR(1 as _); // in assets/app.rc
            if let Ok(icon) = LoadImageW(Some(instance()), number, IMAGE_ICON, w, h, LR_SHARED) {
                data.hIcon = HICON(icon.0);
            }
        }
        data
    }

    fn send(self, message: NOTIFY_ICON_MESSAGE, mut data: NOTIFYICONDATAW) {
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.0;
        unsafe { _ = Shell_NotifyIconW(message, &data) };
    }

    pub fn notify(self, message: &str) {
        let mut data = NOTIFYICONDATAW {
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy("فارسی‌یار", &mut data.szInfoTitle);
        copy(message, &mut data.szInfo);
        self.send(NIM_MODIFY, data);
    }

    pub fn remove(self) {
        self.send(NIM_DELETE, Default::default());
    }

    /// Shows the menu at the mouse and waits for a choice. Messages are handled meanwhile, so the
    /// app must not be borrowed.
    pub fn menu(self, items: &[Item]) -> windows::core::Result<Option<fn(&mut App)>> {
        unsafe {
            let menu = CreatePopupMenu()?;
            for (id, item) in (1..).zip(items) {
                match item {
                    None => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                    Some((title, on, _)) => {
                        let check = if *on { MF_CHECKED } else { MF_UNCHECKED };
                        AppendMenuW(menu, check, id, &HSTRING::from(*title))?
                    }
                }
            }
            let mut at = POINT::default();
            GetCursorPos(&mut at)?;
            _ = SetForegroundWindow(self.0); // otherwise a click elsewhere does not close it
            let flags = TPM_LAYOUTRTL | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY;
            let id = TrackPopupMenuEx(menu, flags.0, at.x, at.y, self.0, None).0 as usize;
            DestroyMenu(menu)?;
            Ok(id.checked_sub(1).and_then(|i| items[i]).map(|item| item.2))
        }
    }
}

/// Windows has no documented way to draw menus dark; these two functions have only a number.
pub fn dark_menus(on: bool) {
    unsafe {
        let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        let set_mode = GetProcAddress(uxtheme, PCSTR(135 as _)); // SetPreferredAppMode
        let flush = GetProcAddress(uxtheme, PCSTR(136 as _)); // FlushMenuThemes
        if let (Some(set_mode), Some(flush)) = (set_mode, flush) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(if on { 2 } else { 3 }); // force dark, force light
            flush();
        }
    }
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }.unwrap_or_default().into()
}

/// Cuts the text to the size of the field and its closing zero.
fn copy(text: &str, field: &mut [u16]) {
    let room = field.len() - 1;
    for (to, unit) in field[..room].iter_mut().zip(text.encode_utf16()) {
        *to = unit;
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match (msg, l.0 as u32) {
        (CLICKED, WM_LBUTTONUP) => crate::on_ui(|cx| crate::open_window(cx, None)),
        (CLICKED, WM_RBUTTONUP) => crate::on_ui(crate::show_tray_menu),
        _ if msg == *TASKBAR_CREATED => Tray(hwnd).send(NIM_ADD, Tray(hwnd).icon()),
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}
