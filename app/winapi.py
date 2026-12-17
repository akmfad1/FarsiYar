"""Windows helpers (ctypes): typing, clipboard, keyboard layouts, autostart."""
import ctypes
import functools
import os
import subprocess
import sys
import time
from ctypes import POINTER, Structure, Union, byref, c_size_t, c_ubyte, c_void_p, c_wchar_p, sizeof
from ctypes.wintypes import DWORD, LONG, RECT, UINT, WORD
from pathlib import Path

import pyperclip

from .config import APP_DIR, APP_NAME, FROZEN, ICON_PATH

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)

VK_BACK, VK_SHIFT, VK_CONTROL, VK_MENU, VK_CAPITAL = 0x08, 0x10, 0x11, 0x12, 0x14
VK_C, VK_V, VK_LWIN, VK_RWIN = 0x43, 0x56, 0x5B, 0x5C
VK_HOME, VK_MASK = 0x24, 0xE8  # 0xE8: unassigned
KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE = 0x0001, 0x0002, 0x0004
WM_INPUTLANGCHANGEREQUEST = 0x0050
MODIFIER_VKS = {VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, *range(0xA0, 0xA6)}
STARTUP_LNK = Path(os.environ["APPDATA"]) / rf"Microsoft\Windows\Start Menu\Programs\Startup\{APP_NAME}.lnk"


class KEYBDINPUT(Structure):
    _fields_ = [("wVk", WORD), ("wScan", WORD), ("dwFlags", DWORD), ("time", DWORD),
                ("dwExtraInfo", c_size_t)]


class MOUSEINPUT(Structure):
    _fields_ = [("dx", LONG), ("dy", LONG), ("mouseData", DWORD), ("dwFlags", DWORD),
                ("time", DWORD), ("dwExtraInfo", c_size_t)]


class _INPUTUNION(Union):
    _fields_ = [("ki", KEYBDINPUT), ("mi", MOUSEINPUT)]


class INPUT(Structure):
    _fields_ = [("type", DWORD), ("u", _INPUTUNION)]


class GUITHREADINFO(Structure):
    _fields_ = [("cbSize", DWORD), ("flags", DWORD), ("hwndActive", c_void_p), ("hwndFocus", c_void_p),
                ("hwndCapture", c_void_p), ("hwndMenuOwner", c_void_p), ("hwndMoveSize", c_void_p),
                ("hwndCaret", c_void_p), ("rcCaret", RECT)]


user32.SendInput.argtypes = [UINT, POINTER(INPUT), ctypes.c_int]
user32.GetForegroundWindow.restype = c_void_p
user32.SetForegroundWindow.argtypes = [c_void_p]
user32.GetWindowThreadProcessId.argtypes = [c_void_p, POINTER(DWORD)]
user32.GetWindowThreadProcessId.restype = DWORD
user32.GetKeyboardLayout.argtypes = [DWORD]
user32.GetKeyboardLayout.restype = c_void_p
user32.GetKeyboardLayoutList.argtypes = [ctypes.c_int, POINTER(c_void_p)]
user32.GetGUIThreadInfo.argtypes = [DWORD, POINTER(GUITHREADINFO)]
user32.PostMessageW.argtypes = [c_void_p, UINT, c_void_p, c_void_p]
user32.MapVirtualKeyExW.argtypes = [UINT, UINT, c_void_p]
user32.ToUnicodeEx.argtypes = [UINT, UINT, POINTER(c_ubyte), c_wchar_p, ctypes.c_int, UINT, c_void_p]
kernel32.OpenProcess.restype = c_void_p
kernel32.QueryFullProcessImageNameW.argtypes = [c_void_p, DWORD, c_wchar_p, POINTER(DWORD)]
kernel32.CloseHandle.argtypes = [c_void_p]


# ---------- typing ----------

def _key(vk=0, scan=0, flags=0):
    return INPUT(type=1, u=_INPUTUNION(ki=KEYBDINPUT(wVk=vk, wScan=scan, dwFlags=flags)))


def _send(inputs):
    arr = (INPUT * len(inputs))(*inputs)
    user32.SendInput(len(inputs), arr, sizeof(INPUT))


def tap_ctrl(vk):
    """Ctrl+key by virtual-key code, so it works whatever keyboard layout is active."""
    _send([_key(VK_CONTROL), _key(vk), _key(vk, flags=KEYEVENTF_KEYUP),
           _key(VK_CONTROL, flags=KEYEVENTF_KEYUP)])


def _tap_each(keys, pause=0.015):
    """Send key presses (vk, scan, flags) one at a time: Windows 11 Notepad (and maybe others) garbles
    a fast burst, e.g. 'ab cd' arrives as 'ab dd' or the first characters after backspaces are lost."""
    for vk, scan, flags in keys:
        _send([_key(vk, scan, flags), _key(vk, scan, flags | KEYEVENTF_KEYUP)])
        time.sleep(pause)


def select_to_line_start():
    """Shift+Home. Without the extended flag Home is numpad 7, which drops the Shift while Num Lock is on."""
    _send([_key(VK_SHIFT), _key(VK_HOME, flags=KEYEVENTF_EXTENDEDKEY),
           _key(VK_HOME, flags=KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
           _key(VK_SHIFT, flags=KEYEVENTF_KEYUP)])


def send_backspaces(n):
    _tap_each([(VK_BACK, 0, 0)] * n)


def send_text(text):
    units = text.encode("utf-16-le")
    _tap_each([(0, int.from_bytes(units[i:i + 2], "little"), KEYEVENTF_UNICODE) for i in range(0, len(units), 2)])


def held(vk):
    return user32.GetAsyncKeyState(vk) & 0x8000


def combo_held():
    """Ctrl, Alt or Win is down (keys pressed with them are shortcuts, not text)."""
    return any(held(vk) for vk in (VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN))


def wait_modifiers_released(timeout=1.0):
    """Hotkeys fire while Ctrl/Alt/Shift are still held; wait so they don't mix with sent keys."""
    if any(held(vk) for vk in (VK_MENU, VK_LWIN, VK_RWIN)):
        # the hotkey's key never reached the app, so releasing Alt alone would open its menu bar (Win:
        # the Start menu); an unassigned key in between prevents that
        _send([_key(VK_MASK), _key(VK_MASK, flags=KEYEVENTF_KEYUP)])
    end = time.time() + timeout
    while time.time() < end and (held(VK_SHIFT) or combo_held()):
        time.sleep(0.02)


def clipboard_text() -> str:
    try:
        return pyperclip.paste()
    except pyperclip.PyperclipException:
        return ""


def paste_text(text: str, keep_clipboard=False):
    """Put the text on the clipboard and paste it where the cursor is (then restore the clipboard)."""
    old = clipboard_text() if keep_clipboard else ""
    pyperclip.copy(text)
    tap_ctrl(VK_V)
    if old:
        time.sleep(0.3)  # the app reads the clipboard after the keys arrive
        pyperclip.copy(old)


def copy_selection(timeout=0.6) -> str:
    """Selected text of the foreground app (via Ctrl+C); the previous clipboard text is restored."""
    wait_modifiers_released()
    old = clipboard_text()
    seq = user32.GetClipboardSequenceNumber()
    tap_ctrl(VK_C)
    end = time.time() + timeout
    while time.time() < end and user32.GetClipboardSequenceNumber() == seq:
        time.sleep(0.02)
    if user32.GetClipboardSequenceNumber() == seq:
        return ""
    time.sleep(0.05)
    text = pyperclip.paste()
    if old:
        pyperclip.copy(old)
    return text


# ---------- windows and keyboard layouts ----------

def foreground():
    """(window handle, thread id, process id) of the foreground window."""
    hwnd = user32.GetForegroundWindow()
    pid = DWORD()
    tid = user32.GetWindowThreadProcessId(hwnd, byref(pid))
    return hwnd, tid, pid.value


def set_foreground(hwnd):
    if hwnd:
        user32.SetForegroundWindow(hwnd)


def process_name(pid) -> str:
    h = kernel32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not h:
        return ""
    try:
        buf, size = ctypes.create_unicode_buffer(260), DWORD(260)
        ok = kernel32.QueryFullProcessImageNameW(h, 0, buf, byref(size))
        return Path(buf.value).name.lower() if ok else ""
    finally:
        kernel32.CloseHandle(h)


def thread_layout(tid) -> int:
    return user32.GetKeyboardLayout(tid) or 0


def keyboard_layouts() -> list:
    n = user32.GetKeyboardLayoutList(0, None)
    arr = (c_void_p * n)()
    user32.GetKeyboardLayoutList(n, arr)
    return [h or 0 for h in arr]


LANG_NAMES = {0x09: "انگلیسی", 0x29: "فارسی", 0x01: "عربی", 0x19: "روسی", 0x1F: "ترکی",
              0x07: "آلمانی", 0x0C: "فرانسوی"}
LANG_CODES = {0x09: "en", 0x29: "fa"}


def layout_lang(hkl) -> str:
    """Two-letter language of a layout, '' when it has no word list."""
    return LANG_CODES.get(hkl & 0x3FF, "")


def layout_label(hkl) -> str:
    return f"{LANG_NAMES.get(hkl & 0x3FF, 'چیدمان')} ({hkl & 0xFFFFFFFF:08X})"


def switch_layout(hkl):
    """Ask the focused window of the foreground app to use this layout."""
    hwnd, tid, _ = foreground()
    gti = GUITHREADINFO(cbSize=sizeof(GUITHREADINFO))
    target = gti.hwndFocus if user32.GetGUIThreadInfo(tid, byref(gti)) and gti.hwndFocus else hwnd
    user32.PostMessageW(target, WM_INPUTLANGCHANGEREQUEST, 0, hkl)


# keys that type a character: space, digits, letters, OEM punctuation
CHAR_VKS = (0x20, *range(0x30, 0x3A), *range(0x41, 0x5B), *range(0xBA, 0xC1), *range(0xDB, 0xE0), 0xE2)


@functools.lru_cache(maxsize=None)
def layout_table(hkl) -> dict:
    """(vk, shift, caps) -> character typed by that key in this layout."""
    table = {}
    state = (c_ubyte * 256)()
    buf = ctypes.create_unicode_buffer(8)
    for vk in CHAR_VKS:
        scan = user32.MapVirtualKeyExW(vk, 0, hkl)
        for shift in (False, True):
            for caps in (False, True):
                state[VK_SHIFT] = 0x80 if shift else 0
                state[VK_CAPITAL] = 1 if caps else 0
                n = user32.ToUnicodeEx(vk, scan, state, buf, 8, 4, hkl)  # 4: keep keyboard state
                if n > 0:
                    table[(vk, shift, caps)] = buf[:n]
    return table


@functools.lru_cache(maxsize=None)
def reverse_table(hkl) -> dict:
    """character -> (vk, shift) in this layout, preferring the unshifted key."""
    rev = {}
    for (vk, shift, caps), ch in sorted(layout_table(hkl).items(), key=lambda kv: kv[0][1]):
        if not caps:
            rev.setdefault(ch, (vk, shift))
    return rev


def convert_text(text, src, dst) -> str:
    """Text typed with layout `src` as it would have come out with layout `dst`."""
    rev, out = reverse_table(src), layout_table(dst)
    return "".join(out.get((*rev[ch], False), ch) if ch in rev else ch for ch in text)


def source_layout(text, a, b):
    """Which of two layouts the text was most likely typed with."""
    ra, rb = reverse_table(a), reverse_table(b)
    score = sum((ch in ra) - (ch in rb) for ch in text)
    return a if score >= 0 else b


# ---------- misc ----------

def set_autostart(on: bool):
    if not on:
        STARTUP_LNK.unlink(missing_ok=True)
        return
    if FROZEN:
        target, args = sys.executable, ""
    else:
        target, args = Path(sys.executable).with_name("pythonw.exe"), f'"{APP_DIR / "main.py"}"'
    ps = (f"$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{STARTUP_LNK}');"
          f"$s.TargetPath='{target}';$s.Arguments='{args}';"
          f"$s.WorkingDirectory='{APP_DIR}';$s.IconLocation='{ICON_PATH}';$s.Save()")
    subprocess.run(["powershell", "-NoProfile", "-Command", ps], check=True,
                   creationflags=subprocess.CREATE_NO_WINDOW)
