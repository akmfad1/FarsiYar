//! Windows helpers: typing, clipboard, keyboard layouts, start with Windows. A layout is its handle as a number.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use arboard::Clipboard;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WPARAM,
};
use windows::Win32::Media::Audio::{WAVEINCAPSW, waveInGetDevCapsW, waveInGetNumDevs};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, MB_ICONERROR,
    MB_RIGHT, MB_RTLREADING, MessageBoxW, PostMessageW, SetForegroundWindow,
    WM_INPUTLANGCHANGEREQUEST,
};
use windows::core::{HSTRING, Interface, PWSTR};

use crate::hotkeys::KeyEvent;

const NO_FLAGS: KEYBD_EVENT_FLAGS = KEYBD_EVENT_FLAGS(0);
const VK_MASK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8); // unassigned

pub fn local_time() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute
    )
}

/// False if another process holds the mutex; it is kept until the program ends.
pub fn first_instance(name: &str) -> bool {
    unsafe {
        CreateMutexW(None, false, &HSTRING::from(name)).is_ok()
            && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// A message box, for an error that keeps the program from starting.
pub fn alert(text: &str) {
    let flags = MB_ICONERROR | MB_RTLREADING | MB_RIGHT;
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from("فارسی‌یار"),
            flags,
        )
    };
}

/// Names of the microphones, cut by Windows to 31 letters.
pub fn microphones() -> Vec<String> {
    (0..unsafe { waveInGetNumDevs() } as usize)
        .map(|i| {
            let mut caps = WAVEINCAPSW::default();
            unsafe { waveInGetDevCapsW(i, &mut caps, size_of::<WAVEINCAPSW>() as u32) };
            let name = caps.szPname; // a copy: the struct is packed
            String::from_utf16_lossy(&name)
                .trim_end_matches('\0')
                .to_string()
        })
        .collect()
}

/// The shortcut that starts the program with Windows.
pub fn startup_link() -> PathBuf {
    let appdata = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default());
    appdata.join(r"Microsoft\Windows\Start Menu\Programs\Startup\FarsiYar.lnk")
}

pub fn set_autostart(link: &Path, on: bool) -> std::io::Result<()> {
    if !on {
        return std::fs::remove_file(link);
    }
    let exe = std::env::current_exe()?;
    unsafe {
        _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shortcut.SetPath(&HSTRING::from(exe.as_path()))?;
        shortcut.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(&exe)))?;
        let file: IPersistFile = shortcut.cast()?;
        file.Save(&HSTRING::from(link), true)?;
    }
    Ok(())
}

// ---------- typing ----------

fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let ki = KEYBDINPUT {
        wVk: vk,
        wScan: scan,
        dwFlags: flags,
        ..Default::default()
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    }
}

fn send(inputs: &[INPUT]) {
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
}

/// A key with a modifier, by virtual-key code, so it works whatever layout is active.
fn chord(modifier: VIRTUAL_KEY, vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) {
    send(&[
        key(modifier, 0, NO_FLAGS),
        key(vk, 0, flags),
        key(vk, 0, flags | KEYEVENTF_KEYUP),
        key(modifier, 0, KEYEVENTF_KEYUP),
    ]);
}

/// One press at a time: Windows 11 Notepad garbles a fast burst ('ab cd' arrives as 'ab dd').
fn tap(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) {
    send(&[key(vk, scan, flags), key(vk, scan, flags | KEYEVENTF_KEYUP)]);
    sleep(Duration::from_millis(15));
}

/// Send a key that the hook held back.
pub fn send_key(k: KeyEvent) {
    let mut flags = NO_FLAGS;
    if k.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !k.down {
        flags |= KEYEVENTF_KEYUP;
    }
    send(&[key(VIRTUAL_KEY(k.vk), k.scan, flags)]);
    if k.down {
        sleep(Duration::from_millis(15)); // as in `tap`
    }
}

/// Without the extended flag Home is numpad 7, which drops the Shift while Num Lock is on.
pub fn select_to_line_start() {
    chord(VK_SHIFT, VK_HOME, KEYEVENTF_EXTENDEDKEY);
}

/// Ten at once: equal keys cannot arrive in a wrong order.
pub fn send_backspaces(n: usize) {
    let press = [key(VK_BACK, 0, NO_FLAGS), key(VK_BACK, 0, KEYEVENTF_KEYUP)];
    for keys in press.repeat(n).chunks(20) {
        send(keys);
        sleep(Duration::from_millis(15)); // as in `tap`
    }
}

pub fn send_text(text: &str) {
    text.encode_utf16()
        .for_each(|unit| tap(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE));
}

pub fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) < 0 }
}

/// The Ctrl, Alt, Shift and Win keys that are down now.
pub fn held_mods() -> HOT_KEY_MODIFIERS {
    [
        (VK_CONTROL, MOD_CONTROL),
        (VK_MENU, MOD_ALT),
        (VK_SHIFT, MOD_SHIFT),
        (VK_LWIN, MOD_WIN),
        (VK_RWIN, MOD_WIN),
    ]
    .into_iter()
    .filter(|(vk, _)| held(*vk))
    .fold(HOT_KEY_MODIFIERS(0), |mods, (_, flag)| mods | flag)
}

/// Hotkeys fire while Ctrl/Alt/Shift are still held; wait so they don't mix with sent keys.
pub fn wait_modifiers_released() {
    let mods = held_mods();
    if mods.contains(MOD_ALT) || mods.contains(MOD_WIN) {
        // the hotkey's key never reached the app, so releasing Alt alone would open its menu bar
        // (Win: the Start menu); an unassigned key in between prevents that
        send(&[key(VK_MASK, 0, NO_FLAGS), key(VK_MASK, 0, KEYEVENTF_KEYUP)]);
    }
    let start = Instant::now();
    while held_mods().0 != 0 && start.elapsed() < Duration::from_secs(1) {
        sleep(Duration::from_millis(20));
    }
}

// ---------- clipboard ----------

pub fn clipboard_text() -> String {
    Clipboard::new()
        .and_then(|mut c| c.get_text())
        .unwrap_or_default()
}

pub fn set_clipboard(text: &str) -> Result<(), arboard::Error> {
    Clipboard::new()?.set_text(text)
}

/// Paste the text where the cursor is; `keep` restores the clipboard after it.
pub fn paste_text(text: &str, keep: bool) -> Result<(), arboard::Error> {
    let old = if keep {
        clipboard_text()
    } else {
        String::new()
    };
    set_clipboard(text)?;
    chord(VK_CONTROL, VK_V, NO_FLAGS);
    if !old.is_empty() {
        sleep(Duration::from_millis(300)); // the app reads the clipboard after the keys arrive
        set_clipboard(&old)?;
    }
    Ok(())
}

/// Selected text of the foreground app (via Ctrl+C); the previous clipboard text is restored.
pub fn copy_selection() -> String {
    wait_modifiers_released();
    let old = clipboard_text();
    let sequence = || unsafe { GetClipboardSequenceNumber() };
    let (before, start) = (sequence(), Instant::now());
    chord(VK_CONTROL, VK_C, NO_FLAGS);
    while sequence() == before {
        if start.elapsed() > Duration::from_millis(600) {
            return String::new();
        }
        sleep(Duration::from_millis(20));
    }
    sleep(Duration::from_millis(50));
    let text = clipboard_text();
    if !old.is_empty() {
        _ = set_clipboard(&old);
    }
    text
}

// ---------- windows and keyboard layouts ----------

#[derive(Clone, Copy)]
pub struct Foreground {
    pub hwnd: HWND,
    pub thread: u32,
    pub process: u32,
}

pub fn foreground() -> Foreground {
    let (hwnd, mut process) = (unsafe { GetForegroundWindow() }, 0);
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    Foreground {
        hwnd,
        thread,
        process,
    }
}

/// Gives the focus to a window; a handle as a number can go to another thread.
pub fn set_foreground(hwnd: isize) {
    unsafe { _ = SetForegroundWindow(HWND(hwnd as _)) };
}

/// Paste the text over the selection in the window it came from.
pub fn paste_into(hwnd: isize, text: &str) -> Result<(), arboard::Error> {
    set_foreground(hwnd);
    sleep(Duration::from_millis(150));
    paste_text(text, false)
}

/// File name of a process in lower case, "" if it cannot be read.
pub fn process_name(pid: u32) -> String {
    let (mut buf, mut len) = ([0u16; 1024], 1024);
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        _ = CloseHandle(process);
        if ok.is_err() {
            return String::new();
        }
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
    path.rsplit('\\').next().unwrap_or_default().into()
}

pub fn thread_layout(thread: u32) -> isize {
    unsafe { GetKeyboardLayout(thread) }.0 as isize
}

pub fn keyboard_layouts() -> Vec<isize> {
    let mut list = vec![HKL::default(); unsafe { GetKeyboardLayoutList(None) } as usize];
    unsafe { GetKeyboardLayoutList(Some(&mut list)) };
    list.into_iter().map(|h| h.0 as isize).collect()
}

/// The two layouts to convert between: the chosen ones, else the first two installed.
pub fn layout_pair(chosen: &[String]) -> (isize, isize) {
    choose_pair(chosen, &keyboard_layouts())
}

fn choose_pair(chosen: &[String], installed: &[isize]) -> (isize, isize) {
    let chosen: Vec<_> = chosen
        .iter()
        // unsigned: a handle may have its top bit set (0xfffffffff0200409)
        .filter_map(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok())
        .map(|h| h as isize)
        .filter(|h| installed.contains(h))
        .collect();
    match (&chosen[..], installed) {
        ([a, b], _) if a != b => (*a, *b),
        (_, [a, b, ..]) => (*a, *b),
        (_, [a]) => (*a, *a),
        _ => (0, 0),
    }
}

/// Language of a layout that has a word list.
pub fn layout_lang(layout: isize) -> Option<&'static str> {
    match layout & 0x3FF {
        0x09 => Some("en"),
        0x29 => Some("fa"),
        _ => None,
    }
}

pub fn layout_label(layout: isize) -> String {
    let lang = match layout & 0x3FF {
        0x09 => "انگلیسی",
        0x29 => "فارسی",
        0x01 => "عربی",
        0x19 => "روسی",
        0x1F => "ترکی",
        0x07 => "آلمانی",
        0x0C => "فرانسوی",
        _ => "چیدمان",
    };
    format!("{lang} ({:08X})", layout as u32)
}

/// Ask the focused window of the foreground app to use this layout.
pub fn switch_layout(layout: isize) {
    let fg = foreground();
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let focused =
            GetGUIThreadInfo(fg.thread, &mut info).is_ok() && !info.hwndFocus.is_invalid();
        let target = if focused { info.hwndFocus } else { fg.hwnd };
        _ = PostMessageW(
            Some(target),
            WM_INPUTLANGCHANGEREQUEST,
            WPARAM(0),
            LPARAM(layout),
        );
    }
}

/// Keys that type a character: space, digits, letters, punctuation.
fn char_keys() -> impl Iterator<Item = u16> {
    [0x20]
        .into_iter()
        .chain(0x30..0x3A)
        .chain(0x41..0x5B)
        .chain(0xBA..0xC1)
        .chain(0xDB..0xE0)
        .chain([0xE2])
}

pub fn is_char_key(vk: u16) -> bool {
    char_keys().any(|k| k == vk)
}

pub struct Layout {
    /// (key, shift) -> what it types
    typed: HashMap<(u16, bool), String>,
    /// character -> (key, shift), preferring the unshifted key
    keys: HashMap<char, (u16, bool)>,
}

impl Layout {
    /// The table of a layout; read from Windows once.
    pub fn of(layout: isize) -> Arc<Layout> {
        static CACHE: LazyLock<Mutex<HashMap<isize, Arc<Layout>>>> =
            LazyLock::new(Default::default);
        CACHE
            .lock()
            .unwrap()
            .entry(layout)
            .or_insert_with(|| Arc::new(Self::read(layout)))
            .clone()
    }

    fn read(layout: isize) -> Layout {
        let hkl = Some(HKL(layout as _));
        let (mut typed, mut keys) = (HashMap::new(), HashMap::new());
        for shift in [false, true] {
            let mut state = [0u8; 256];
            state[VK_SHIFT.0 as usize] = if shift { 0x80 } else { 0 };
            for vk in char_keys() {
                let mut buf = [0u16; 8];
                let scan = unsafe { MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_VSC, hkl) };
                // 4: keep the keyboard state
                let n = unsafe { ToUnicodeEx(vk as u32, scan, &state, &mut buf, 4, hkl) };
                if n > 0 {
                    let text = String::from_utf16_lossy(&buf[..n as usize]);
                    let mut chars = text.chars();
                    if let (Some(c), None) = (chars.next(), chars.next()) {
                        keys.entry(c).or_insert((vk, shift));
                    }
                    typed.insert((vk, shift), text);
                }
            }
        }
        Layout { typed, keys }
    }

    pub fn typed(&self, vk: u16, shift: bool) -> Option<&str> {
        self.typed.get(&(vk, shift)).map(String::as_str)
    }
}

/// Text typed with layout `src` as it would have come out with layout `dst`.
pub fn convert_text(text: &str, src: isize, dst: isize) -> String {
    let (src, dst) = (Layout::of(src), Layout::of(dst));
    text.chars()
        .map(|c| {
            let typed = src
                .keys
                .get(&c)
                .and_then(|&(vk, shift)| dst.typed(vk, shift));
            typed.map_or_else(|| c.to_string(), String::from)
        })
        .collect()
}

/// Which of two layouts the text was most likely typed with.
pub fn source_layout(text: &str, a: isize, b: isize) -> isize {
    let (la, lb) = (Layout::of(a), Layout::of(b));
    let score: i32 = text
        .chars()
        .map(|c| la.keys.contains_key(&c) as i32 - lb.keys.contains_key(&c) as i32)
        .sum();
    if score >= 0 { a } else { b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_startup_shortcut_is_made_and_removed() {
        let link = std::env::temp_dir().join(format!("farsiyar-{}.lnk", std::process::id()));
        set_autostart(&link, true).unwrap();
        assert!(std::fs::metadata(&link).unwrap().len() > 0);
        set_autostart(&link, false).unwrap();
        assert!(!link.exists());
    }

    #[test]
    fn chosen_layouts_win_when_installed() {
        let special = 0xfffffffff0200409_u64 as isize;
        let installed = [0x4090409, 0x4290429, special];
        let pair = |list: &[&str]| {
            choose_pair(
                &list.iter().map(|h| h.to_string()).collect::<Vec<_>>(),
                &installed,
            )
        };
        assert_eq!(
            pair(&["0xfffffffff0200409", "0x4290429"]),
            (special, 0x4290429)
        );
        for list in [
            &[][..],
            &["0x4290429"],
            &["0x4290429", "0x4290429"],
            &["0x4290429", "0x4010401"],
        ] {
            assert_eq!(pair(list), (0x4090409, 0x4290429), "{list:?}");
        }
        assert_eq!(choose_pair(&[], &[0x4090409]), (0x4090409, 0x4090409));
    }
}
