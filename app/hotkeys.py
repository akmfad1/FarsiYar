"""Global hotkeys (RegisterHotKey) and a listen-only low-level keyboard/mouse hook."""
import ctypes
import threading
from ctypes import WINFUNCTYPE, Structure, c_int, c_size_t, c_ssize_t, c_void_p
from ctypes.wintypes import DWORD, MSG

from PySide6.QtCore import Signal
from PySide6.QtWidgets import QWidget

from .winapi import held, kernel32, user32

MODS = {"ctrl": 0x2, "alt": 0x1, "shift": 0x4, "win": 0x8}
MOD_NOREPEAT = 0x4000
WM_HOTKEY = 0x0312
KEYS = {"space": 0x20, "pause": 0x13, "break": 0x03, "scrolllock": 0x91, "esc": 0x1B, "tab": 0x09,
        "enter": 0x0D, "backspace": 0x08, "insert": 0x2D, "delete": 0x2E, "home": 0x24, "end": 0x23,
        "pageup": 0x21, "pagedown": 0x22, "left": 0x25, "up": 0x26, "right": 0x27, "down": 0x28,
        "printscreen": 0x2C, "capslock": 0x14, "numlock": 0x90, "apps": 0x5D,
        ";": 0xBA, "=": 0xBB, ",": 0xBC, "-": 0xBD, ".": 0xBE, "/": 0xBF, "`": 0xC0,
        "[": 0xDB, "\\": 0xDC, "]": 0xDD, "'": 0xDE,
        **{chr(c).lower(): c for c in range(0x41, 0x5B)}, **{str(d): 0x30 + d for d in range(10)},
        **{f"f{n}": 0x6F + n for n in range(1, 25)}, **{f"num{d}": 0x60 + d for d in range(10)}}
VK_NAMES = {vk: name for name, vk in KEYS.items()}
DISPLAY = {"ctrl": "Ctrl", "alt": "Alt", "shift": "Shift", "win": "Win", "space": "Space",
           "pause": "Pause", "break": "Break", "scrolllock": "Scroll Lock", "esc": "Esc",
           "pageup": "Page Up", "pagedown": "Page Down", "printscreen": "Print Screen",
           "capslock": "Caps Lock", "numlock": "Num Lock", "insert": "Insert", "delete": "Delete",
           "home": "Home", "end": "End", "tab": "Tab", "enter": "Enter", "backspace": "Backspace",
           "left": "Left", "right": "Right", "up": "Up", "down": "Down", "apps": "Menu"}


def parse(combo: str):
    """'ctrl+alt+space' -> (modifier flags, virtual-key code), or None if invalid."""
    mods, vk = 0, None
    for part in combo.lower().replace(" ", "").split("+"):
        if part in MODS:
            mods |= MODS[part]
        elif part in KEYS and vk is None:
            vk = KEYS[part]
        else:
            return None
    return (mods, vk) if vk is not None else None


def held_mods() -> int:
    """Modifier flags (as in MODS) of the Ctrl/Alt/Shift/Win keys that are down now."""
    keys = {"ctrl": (0x11,), "alt": (0x12,), "shift": (0x10,), "win": (0x5B, 0x5C)}
    return sum(MODS[m] for m, vks in keys.items() if any(held(vk) for vk in vks))


def combo_name(mods, vk) -> str:
    names = [m for m, flag in MODS.items() if mods & flag]
    return "+".join(names + [VK_NAMES.get(vk, f"vk{vk}")])


def display(combo: str) -> str:
    return " + ".join(DISPLAY.get(p, p.upper()) for p in combo.split("+")) if combo else ""


class HotkeyManager(QWidget):
    """Hidden window that owns the global hotkeys and turns WM_HOTKEY into a signal."""
    triggered = Signal(str)

    def __init__(self):
        super().__init__()
        self.hwnd = c_void_p(int(self.winId()))
        self.names = {}  # hotkey id -> action name
        self.combos = set()  # (modifier flags, vk) of the registered hotkeys

    def set_all(self, bindings: dict) -> dict:
        """Replace all hotkeys; returns {name: 'invalid' | 'taken'} (taken: another program owns it)."""
        for i in self.names:
            user32.UnregisterHotKey(self.hwnd, i)
        self.names = {}
        self.combos = set()
        errors = {}
        for i, (name, combo) in enumerate(bindings.items(), 1):
            parsed = parse(combo) if combo else None
            if combo and not parsed:
                errors[name] = "invalid"
            elif parsed and user32.RegisterHotKey(self.hwnd, i, parsed[0] | MOD_NOREPEAT, parsed[1]):
                self.names[i] = name
                self.combos.add(parsed)
            elif parsed:
                errors[name] = "taken"
        return errors

    def nativeEvent(self, event_type, message):
        msg = MSG.from_address(int(message))
        if msg.message == WM_HOTKEY and msg.wParam in self.names:
            self.triggered.emit(self.names[msg.wParam])
            return True, 0
        return False, 0


# ---------- low-level hook ----------

class MSLLHOOKSTRUCT(Structure):
    _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long), ("mouseData", DWORD), ("flags", DWORD),
                ("time", DWORD), ("dwExtraInfo", c_size_t)]


class KBDLLHOOKSTRUCT(Structure):
    _fields_ = [("vkCode", DWORD), ("scanCode", DWORD), ("flags", DWORD), ("time", DWORD),
                ("dwExtraInfo", c_size_t)]


HOOKPROC = WINFUNCTYPE(c_ssize_t, c_int, c_size_t, c_ssize_t)
user32.SetWindowsHookExW.argtypes = [c_int, HOOKPROC, c_void_p, DWORD]
user32.SetWindowsHookExW.restype = c_void_p
user32.CallNextHookEx.argtypes = [c_void_p, c_int, c_size_t, c_ssize_t]
user32.CallNextHookEx.restype = c_ssize_t
kernel32.GetModuleHandleW.restype = c_void_p
WH_KEYBOARD_LL, WH_MOUSE_LL = 13, 14
WM_KEYDOWN, WM_SYSKEYDOWN = 0x100, 0x104
MOUSE_DOWNS = {0x201, 0x204, 0x207}  # left, right, middle button down
WM_LBUTTONDOWN, WM_LBUTTONUP = 0x201, 0x202
LLKHF_INJECTED = 0x10


class KeyboardHook:
    """Watches (never blocks) keys and mouse clicks on its own thread.

    on_key(vk, down) and on_mouse(message, x, y) run on the hook thread and must return fast; on_mouse gets
    the button downs and the left-button up.
    """

    def __init__(self, on_key, on_mouse):
        self.on_key, self.on_mouse = on_key, on_mouse
        # keep references: the callbacks must outlive the hooks
        self._kb = HOOKPROC(self._kb_proc)
        self._mouse = HOOKPROC(self._mouse_proc)

    def start(self):
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        mod = kernel32.GetModuleHandleW(None)
        user32.SetWindowsHookExW(WH_KEYBOARD_LL, self._kb, mod, 0)
        user32.SetWindowsHookExW(WH_MOUSE_LL, self._mouse, mod, 0)
        msg = MSG()
        while user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
            pass

    def _kb_proc(self, code, wparam, lparam):
        if code >= 0:
            k = KBDLLHOOKSTRUCT.from_address(lparam)
            if not k.flags & LLKHF_INJECTED:
                try:
                    self.on_key(k.vkCode, wparam in (WM_KEYDOWN, WM_SYSKEYDOWN))
                except Exception as e:  # never let an error break typing
                    print("hook error:", e)
        return user32.CallNextHookEx(None, code, wparam, lparam)

    def _mouse_proc(self, code, wparam, lparam):
        if code >= 0 and (wparam in MOUSE_DOWNS or wparam == WM_LBUTTONUP):
            try:
                m = MSLLHOOKSTRUCT.from_address(lparam)
                self.on_mouse(wparam, m.x, m.y)
            except Exception as e:
                print("hook error:", e)
        return user32.CallNextHookEx(None, code, wparam, lparam)
