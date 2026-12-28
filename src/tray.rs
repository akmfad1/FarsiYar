//! The icon next to the clock, its notifications, and menus.
use std::sync::LazyLock;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

use farsiyar::win;
use gpui_kit::App;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCSTR, PCWSTR, w};

use crate::dictation::State;

const CLICKED: u32 = WM_APP;
/// Explorer sends it to all windows when it starts again and has lost the icons.
static TASKBAR_CREATED: LazyLock<u32> =
    LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });

/// The owner of an open menu that did not take the focus, else 0. Windows does not close such a menu
/// at a click elsewhere, so the hook thread does.
static QUIET_MENU: AtomicIsize = AtomicIsize::new(0);

pub type Action = Box<dyn FnOnce(&mut App)>;

pub enum Item {
    Line,
    /// Text that cannot be chosen
    Note(&'static str),
    /// Title, check mark, action
    Entry(String, bool, Action),
    Menu(&'static str, Vec<Item>),
}

impl Item {
    pub fn new(title: impl Into<String>, action: impl FnOnce(&mut App) + 'static) -> Self {
        Self::checked(title, false, action)
    }

    pub fn checked(
        title: impl Into<String>,
        on: bool,
        action: impl FnOnce(&mut App) + 'static,
    ) -> Self {
        Item::Entry(title.into(), on, Box::new(action))
    }
}

/// Fills a menu; the number of an entry is its place in `actions`, from 1.
unsafe fn build(items: Vec<Item>, actions: &mut Vec<Action>) -> windows::core::Result<HMENU> {
    unsafe {
        let menu = CreatePopupMenu()?;
        for item in items {
            match item {
                Item::Line => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                Item::Note(text) => AppendMenuW(menu, MF_GRAYED, 0, &HSTRING::from(text))?,
                Item::Entry(title, on, action) => {
                    actions.push(action);
                    let check = if on { MF_CHECKED } else { MF_UNCHECKED };
                    let title = title.replace('&', "&&"); // a single one underlines a letter
                    AppendMenuW(menu, check, actions.len(), &HSTRING::from(title))?
                }
                Item::Menu(title, items) => {
                    let inner = build(items, actions)?;
                    AppendMenuW(menu, MF_POPUP, inner.0 as usize, &HSTRING::from(title))?
                }
            }
        }
        Ok(menu)
    }
}

/// A click at this place or, without one, a key; for the hook thread.
pub fn close_quiet_menu(click: Option<(i32, i32)>) {
    let owner = QUIET_MENU.load(Relaxed);
    if owner == 0 {
        return;
    }
    unsafe {
        if let Some((x, y)) = click {
            let mut class = [0; 16];
            let n = GetClassNameW(WindowFromPoint(POINT { x, y }), &mut class) as usize;
            if String::from_utf16_lossy(&class[..n]) == "#32768" {
                return; // on the menu itself
            }
        }
        _ = PostMessageW(Some(HWND(owner as _)), WM_CANCELMODE, WPARAM(0), LPARAM(0));
    }
}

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
            tray.send(NIM_ADD, tray.icon(State::Idle));
            Ok(tray)
        }
    }

    fn icon(self, state: State) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: CLICKED,
            ..Default::default()
        };
        copy(&format!("فارسی‌یار: {}", state.text()), &mut data.szTip);
        unsafe {
            let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
            let number = PCWSTR((state as usize + 1) as _); // in assets/app.rc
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

    pub fn show_state(self, state: State) {
        self.send(NIM_MODIFY, self.icon(state));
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

    /// Shows a menu at the mouse and waits for a choice. Messages are handled meanwhile, so the app
    /// must not be borrowed. Without `focus` the program below keeps it, and its selection.
    pub fn menu(self, items: Vec<Item>, focus: bool) -> windows::core::Result<Option<Action>> {
        let mut actions = vec![];
        unsafe {
            let menu = build(items, &mut actions)?;
            let mut at = POINT::default();
            GetCursorPos(&mut at)?;
            if focus {
                _ = SetForegroundWindow(self.0); // otherwise a click elsewhere does not close it
            } else if win::foreground().process != std::process::id() {
                QUIET_MENU.store(self.0.0 as isize, Relaxed);
            }
            let flags = TPM_LAYOUTRTL | TPM_RETURNCMD | TPM_NONOTIFY;
            let id = TrackPopupMenuEx(menu, flags.0, at.x, at.y, self.0, None).0 as usize;
            QUIET_MENU.store(0, Relaxed);
            DestroyMenu(menu)?;
            Ok((id > 0).then(|| actions.swap_remove(id - 1)))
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
        (CLICKED, NIN_BALLOONUSERCLICK) => crate::on_ui(crate::notice_clicked),
        (CLICKED, WM_RBUTTONUP) => crate::on_ui(crate::show_tray_menu),
        _ if msg == *TASKBAR_CREATED => crate::on_ui(move |cx| {
            let app = cx.global::<crate::FarsiYar>();
            let state = app.services.dictation.state();
            app.tray.send(NIM_ADD, app.tray.icon(state));
        }),
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}
