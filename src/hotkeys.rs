//! Global hotkeys and a keyboard/mouse hook that only listens, together on one thread of their own.
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// (modifiers, virtual key)
pub type Combo = (u32, u16);

const MODS: [(&str, HOT_KEY_MODIFIERS, &str); 4] = [
    ("ctrl", MOD_CONTROL, "Ctrl"),
    ("alt", MOD_ALT, "Alt"),
    ("shift", MOD_SHIFT, "Shift"),
    ("win", MOD_WIN, "Win"),
];
/// name in config.json, virtual key, name on screen
const KEYS: [(&str, u16, &str); 33] = [
    ("space", 0x20, "Space"),
    ("pause", 0x13, "Pause"),
    ("break", 0x03, "Break"),
    ("scrolllock", 0x91, "Scroll Lock"),
    ("esc", 0x1B, "Esc"),
    ("tab", 0x09, "Tab"),
    ("enter", 0x0D, "Enter"),
    ("backspace", 0x08, "Backspace"),
    ("insert", 0x2D, "Insert"),
    ("delete", 0x2E, "Delete"),
    ("home", 0x24, "Home"),
    ("end", 0x23, "End"),
    ("pageup", 0x21, "Page Up"),
    ("pagedown", 0x22, "Page Down"),
    ("left", 0x25, "Left"),
    ("up", 0x26, "Up"),
    ("right", 0x27, "Right"),
    ("down", 0x28, "Down"),
    ("printscreen", 0x2C, "Print Screen"),
    ("capslock", 0x14, "Caps Lock"),
    ("numlock", 0x90, "Num Lock"),
    ("apps", 0x5D, "Menu"),
    (";", 0xBA, ";"),
    ("=", 0xBB, "="),
    (",", 0xBC, ","),
    ("-", 0xBD, "-"),
    (".", 0xBE, "."),
    ("/", 0xBF, "/"),
    ("`", 0xC0, "`"),
    ("[", 0xDB, "["),
    ("\\", 0xDC, "\\"),
    ("]", 0xDD, "]"),
    ("'", 0xDE, "'"),
];

fn key_code(name: &str) -> Option<u16> {
    if let Some(k) = KEYS.iter().find(|k| k.0 == name) {
        return Some(k.1);
    }
    let number = |prefix, max| {
        name.strip_prefix(prefix)?
            .parse()
            .ok()
            .filter(|n: &u16| *n <= max)
    };
    match name.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase() as u16),
        [b'n', b'u', b'm', _] => number("num", 9).map(|n| 0x60 + n),
        _ => number("f", 24).filter(|n| *n > 0).map(|n| 0x6F + n),
    }
}

/// "ctrl+alt+space" -> its modifiers and key, None if invalid.
pub fn parse(combo: &str) -> Option<Combo> {
    let (mut mods, mut key) = (0, None);
    for part in combo.to_lowercase().replace(' ', "").split('+') {
        if let Some(m) = MODS.iter().find(|m| m.0 == part) {
            mods |= m.1.0;
        } else if key.is_none() {
            key = Some(key_code(part)?);
        } else {
            return None;
        }
    }
    Some((mods, key?))
}

/// The name of a pressed combination as config.json keeps it.
pub fn combo_name((mods, vk): Combo) -> String {
    let key = match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_lowercase().to_string(),
        0x60..=0x69 => format!("num{}", vk - 0x60),
        0x70..=0x87 => format!("f{}", vk - 0x6F),
        _ => KEYS
            .iter()
            .find(|k| k.1 == vk)
            .map_or_else(|| format!("vk{vk}"), |k| k.0.into()),
    };
    let mods = MODS
        .iter()
        .filter(|m| mods & m.1.0 != 0)
        .map(|m| m.0.to_string());
    mods.chain([key]).collect::<Vec<_>>().join("+")
}

pub fn display(combo: &str) -> String {
    let name = |part: &str| {
        let m = MODS.iter().find(|m| m.0 == part).map(|m| m.2);
        m.or_else(|| KEYS.iter().find(|k| k.0 == part).map(|k| k.2))
            .map_or_else(|| part.to_uppercase(), Into::into)
    };
    if combo.is_empty() {
        String::new()
    } else {
        combo.split('+').map(name).collect::<Vec<_>>().join(" + ")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HotkeyError {
    Invalid,
    /// Another program owns it
    Taken,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    /// The right or middle button went down
    Down,
    LeftDown,
    LeftUp,
}

/// A key as the hook sees it, with all it takes to send it again.
#[derive(Clone, Copy)]
pub struct KeyEvent {
    pub vk: u16,
    pub scan: u16,
    pub extended: bool,
    pub down: bool,
}

/// Called on the hook thread: `key` and `mouse` must return fast, `hotkey` too.
pub struct Handlers {
    pub hotkey: Box<dyn Fn(&str)>,
    /// Returns whether to hold the key back from the apps
    pub key: Box<dyn Fn(KeyEvent) -> bool>,
    pub mouse: Box<dyn Fn(Mouse, i32, i32)>,
}

type Request = (Vec<(String, String)>, Sender<HashMap<String, HotkeyError>>);

pub struct Hotkeys {
    thread: u32,
    requests: Sender<Request>,
}

thread_local!(static HANDLERS: RefCell<Option<Handlers>> = const { RefCell::new(None) });

impl Hotkeys {
    /// `handlers` gets the list of the registered combinations, which `key` needs to skip them.
    pub fn start(
        handlers: impl FnOnce(Arc<Mutex<Vec<Combo>>>) -> Handlers + Send + 'static,
    ) -> Self {
        let (requests, inbox) = channel();
        let (ready, started) = channel();
        thread::spawn(move || {
            let registered = Arc::new(Mutex::new(vec![]));
            HANDLERS.set(Some(handlers(registered.clone())));
            unsafe {
                // creates the message queue, so that `set_all` can post to it
                _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
                for hook in [
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0),
                    SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0),
                ] {
                    if let Err(e) = hook {
                        eprintln!("hook error: {e}");
                    }
                }
                _ = ready.send(GetCurrentThreadId());
            }
            run(&inbox, &registered);
        });
        Hotkeys {
            thread: started.recv().expect("hook thread"),
            requests,
        }
    }

    /// Replace all hotkeys (name, combination); returns those that could not be registered.
    pub fn set_all(&self, bindings: Vec<(String, String)>) -> HashMap<String, HotkeyError> {
        let (reply, errors) = channel();
        _ = self.requests.send((bindings, reply));
        unsafe { _ = PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
        errors.recv().unwrap_or_default()
    }
}

fn run(inbox: &Receiver<Request>, registered: &Mutex<Vec<Combo>>) {
    let mut names: Vec<(i32, String)> = vec![];
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == WM_HOTKEY
            && let Some((_, name)) = names.iter().find(|(id, _)| *id as usize == msg.wParam.0)
        {
            HANDLERS.with_borrow(|h| (h.as_ref().unwrap().hotkey)(name));
        }
        for (bindings, reply) in inbox.try_iter() {
            for (id, _) in names.drain(..) {
                unsafe { _ = UnregisterHotKey(None, id) };
            }
            let (mut combos, mut errors) = (vec![], HashMap::new());
            for (id, (name, combo)) in (1..).zip(bindings) {
                if combo.is_empty() {
                    continue;
                }
                let Some((mods, vk)) = parse(&combo) else {
                    errors.insert(name, HotkeyError::Invalid);
                    continue;
                };
                match unsafe {
                    RegisterHotKey(None, id, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk as u32)
                } {
                    Ok(()) => {
                        names.push((id, name));
                        combos.push((mods, vk));
                    }
                    Err(_) => _ = errors.insert(name, HotkeyError::Taken),
                }
            }
            *registered.lock().unwrap() = combos;
            _ = reply.send(errors);
        }
    }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if !k.flags.contains(LLKHF_INJECTED) {
            let key = KeyEvent {
                vk: k.vkCode as u16,
                scan: k.scanCode as u16,
                extended: k.flags.contains(LLKHF_EXTENDED),
                down: matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
            };
            if HANDLERS.with_borrow(|h| (h.as_ref().unwrap().key)(key)) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let event = match wparam.0 as u32 {
        WM_LBUTTONDOWN => Some(Mouse::LeftDown),
        WM_RBUTTONDOWN | WM_MBUTTONDOWN => Some(Mouse::Down),
        WM_LBUTTONUP => Some(Mouse::LeftUp),
        _ => None,
    };
    if let (0.., Some(event)) = (code, event) {
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        HANDLERS.with_borrow(|h| (h.as_ref().unwrap().mouse)(event, m.pt.x, m.pt.y));
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combinations_parse_and_print() {
        for name in [
            "ctrl+alt+space",
            "shift+pause",
            "scrolllock",
            "f24",
            "num0",
            "ctrl+;",
            "win+a",
            "alt+5",
        ] {
            assert_eq!(combo_name(parse(name).unwrap()), name);
        }
        assert_eq!(
            parse("Ctrl + Alt + T"),
            Some((MOD_CONTROL.0 | MOD_ALT.0, 0x54))
        );
        for bad in ["", "ctrl", "a+b", "f25", "f0", "num10", "ctrl+nothing"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(display("ctrl+scrolllock"), "Ctrl + Scroll Lock");
        assert_eq!(display("alt+t"), "Alt + T");
    }

    #[test]
    fn hotkeys_register_and_report_conflicts() {
        let (send, list) = channel();
        let hotkeys = Hotkeys::start(move |registered| {
            send.send(registered).unwrap();
            Handlers {
                hotkey: Box::new(|_| ()),
                key: Box::new(|_| false),
                mouse: Box::new(|_, _, _| ()),
            }
        });
        let list = list.recv().unwrap();
        let set = |list: &[(&str, &str)]| {
            hotkeys.set_all(
                list.iter()
                    .map(|(n, c)| (n.to_string(), c.to_string()))
                    .collect(),
            )
        };
        let rare = "ctrl+alt+shift+f22";
        let errors = set(&[("a", rare), ("b", rare), ("c", "ctrl+x+y"), ("d", "")]);
        assert_eq!(
            errors,
            HashMap::from([
                ("b".into(), HotkeyError::Taken),
                ("c".into(), HotkeyError::Invalid)
            ])
        );
        assert_eq!(*list.lock().unwrap(), [parse(rare).unwrap()]);
        assert!(set(&[("b", rare)]).is_empty());
        assert!(set(&[]).is_empty() && list.lock().unwrap().is_empty());
    }
}
