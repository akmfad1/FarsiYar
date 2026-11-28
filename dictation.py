"""Persian voice typing for Windows (Hormouz API) with a tray icon and settings window.

Press the hotkey to start recording, press it again to stop; the transcript is
pasted where the cursor is (and left on the clipboard).
"""
import base64
import ctypes
import io
import json
import os
import queue
import re
import subprocess
import sys
import threading
import time
import tkinter as tk
import tkinter.font as tkfont
import wave
import winsound
from pathlib import Path
from tkinter import ttk

import keyboard
import numpy as np
import pyperclip
import pystray
import requests
import sounddevice as sd
import sv_ttk
from PIL import Image, ImageDraw, ImageTk

APP_NAME = "Persian Dictation"
APP_DIR = Path(__file__).resolve().parent
CONFIG_PATH = APP_DIR / "config.json"
LOG_PATH = APP_DIR / "last_response.json"
STARTUP_LNK = Path(os.environ["APPDATA"]) / r"Microsoft\Windows\Start Menu\Programs\Startup\Persian Dictation.lnk"
SAMPLE_RATE = 16000

DEFAULT_CONFIG = {
    "api_base": "https://api.hormouz.net/v1",
    "api_key": "",
    "model": "elevenlabs/scribe-v2",
    "language": "fa",
    "fix_model": "google/gemini-3.1-flash-lite",  # "" keeps Latin words as they are
    "hotkey": "ctrl+alt+space",
    "microphone": "",  # "" = Windows default
    "max_seconds": 120,
}
STT_MODELS = ["elevenlabs/scribe-v2", "openai/gpt-4o-transcribe",
              "openai/gpt-4o-mini-transcribe", "openai/whisper-large-v3"]
FIX_MODELS = ["google/gemini-3.1-flash-lite", "anthropic/claude-haiku-5.5"]
LANGUAGES = {"fa": "فارسی", "en": "انگلیسی", "": "تشخیص خودکار"}
OFF = "خاموش"
DEFAULT_MIC = "پیش‌فرض ویندوز"


def load_config():
    saved = json.loads(CONFIG_PATH.read_text(encoding="utf-8")) if CONFIG_PATH.exists() else {}
    return {**DEFAULT_CONFIG, **saved}


def save_config(cfg):
    CONFIG_PATH.write_text(json.dumps(cfg, indent=2, ensure_ascii=False), encoding="utf-8")


# ---------- audio ----------

def to_wav(samples: np.ndarray) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SAMPLE_RATE)
        w.writeframes(samples.tobytes())
    return buf.getvalue()


def _mme_inputs():
    """(index, name) of each microphone, once (MME host API lists every device once)."""
    mme = next(i for i, h in enumerate(sd.query_hostapis()) if h["name"] == "MME")
    return [(i, d["name"]) for i, d in enumerate(sd.query_devices())
            if d["hostapi"] == mme and d["max_input_channels"] > 0 and "Mapper" not in d["name"]]


def input_devices():
    return [name for _, name in _mme_inputs()]


class Recorder:
    def __init__(self):
        self.chunks = queue.Queue()
        self.stream = None

    def start(self, mic_name=""):
        """Open the mic and wait until audio really flows (Bluetooth mics need ~1 s)."""
        self.chunks = queue.Queue()
        first = threading.Event()
        device = next((i for i, n in _mme_inputs() if n == mic_name), None) if mic_name else None

        def callback(data, *_):
            self.chunks.put(data.copy())
            first.set()

        self.stream = sd.InputStream(samplerate=SAMPLE_RATE, channels=1, dtype="int16",
                                     device=device, callback=callback)
        self.stream.start()
        first.wait(3)

    def stop(self) -> np.ndarray:
        self.stream.stop()
        self.stream.close()
        self.stream = None
        parts = []
        while not self.chunks.empty():
            parts.append(self.chunks.get())
        return np.concatenate(parts) if parts else np.zeros((0, 1), dtype="int16")


# ---------- Hormouz API ----------

def _auth(cfg):
    return {"Authorization": f"Bearer {cfg['api_key']}"}


def transcribe(cfg, wav_bytes: bytes) -> str:
    body = {"model": cfg["model"],
            "input_audio": {"data": base64.b64encode(wav_bytes).decode(), "format": "wav"}}
    if cfg["language"]:
        body["language"] = cfg["language"]
    r = requests.post(f"{cfg['api_base']}/audio/transcriptions", headers=_auth(cfg),
                      json=body, timeout=120)
    LOG_PATH.write_text(r.text, encoding="utf-8")
    if not r.ok:
        raise RuntimeError(f"HTTP {r.status_code}: {r.text[:200]}")
    # drop audio-event tags such as "[صدای محیط]"
    return re.sub(r"\[[^\]]*\]", "", r.json().get("text", "")).strip()


FIX_PROMPT = (
    "You fix Persian speech-to-text output. Some Persian words (often loanwords) came out in Latin "
    "letters. Rewrite every Latin-letter word in Persian script, the way a Persian speaker says and "
    "writes it (e.g. Test -> تست, type -> تایپ, Python -> پایتون). Do not change, add, translate or "
    "remove anything else. Reply with the corrected text only.")


def to_persian_script(cfg, text: str) -> str:
    """Rewrite Latin-letter words in Persian script; keep the original text if anything fails."""
    if not cfg["fix_model"] or not re.search(r"[A-Za-z]", text):
        return text
    try:
        r = requests.post(
            f"{cfg['api_base']}/chat/completions", headers=_auth(cfg), timeout=30,
            json={"model": cfg["fix_model"], "temperature": 0, "max_tokens": 1000,
                  "messages": [{"role": "system", "content": FIX_PROMPT},
                               {"role": "user", "content": text}]})
        r.raise_for_status()
        return r.json()["choices"][0]["message"]["content"].strip() or text
    except Exception as e:
        print("persian-script fix failed:", e)
        return text


def check_connection(api_base, api_key) -> str:
    """Free call (model list) to validate the address and key."""
    r = requests.get(f"{api_base}/models", headers={"Authorization": f"Bearer {api_key}"}, timeout=20)
    if r.status_code == 401:
        raise RuntimeError("کلید API نادرست است")
    r.raise_for_status()
    data = r.json()
    return f"اتصال برقرار است ({len(data.get('data', data))} مدل)"


# ---------- Windows helpers ----------

VK_CONTROL, VK_V, KEYEVENTF_KEYUP = 0x11, 0x56, 0x0002


def paste_text(text: str):
    """Put the text on the clipboard and paste it where the cursor is."""
    pyperclip.copy(text)
    # virtual-key codes, so Ctrl+V works whatever keyboard layout is active
    user32 = ctypes.windll.user32
    user32.keybd_event(VK_CONTROL, 0, 0, 0)
    user32.keybd_event(VK_V, 0, 0, 0)
    user32.keybd_event(VK_V, 0, KEYEVENTF_KEYUP, 0)
    user32.keybd_event(VK_CONTROL, 0, KEYEVENTF_KEYUP, 0)


def set_autostart(on: bool):
    if not on:
        STARTUP_LNK.unlink(missing_ok=True)
        return
    pyw = Path(sys.executable).with_name("pythonw.exe")
    ps = (f"$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{STARTUP_LNK}');"
          f"$s.TargetPath='{pyw}';$s.Arguments='\"{APP_DIR / 'dictation.py'}\"';"
          f"$s.WorkingDirectory='{APP_DIR}';$s.Save()")
    subprocess.run(["powershell", "-NoProfile", "-Command", ps], check=True,
                   creationflags=subprocess.CREATE_NO_WINDOW)


def windows_dark_mode() -> bool:
    try:
        import winreg
        key = winreg.OpenKey(winreg.HKEY_CURRENT_USER,
                             r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        return winreg.QueryValueEx(key, "AppsUseLightTheme")[0] == 0
    except OSError:
        return False


# ---------- tray icon ----------

COLORS = {"idle": "#2E9E8F", "recording": "#E5484D", "busy": "#F5A524", "error": "#8B8D98"}
STATUS_TEXT = {"idle": "آماده", "recording": "در حال ضبط…", "busy": "در حال تبدیل…", "error": "خطا"}


def make_icon(color, size=64):
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    s = size / 64
    w = max(2, int(4 * s))
    d.ellipse((1, 1, size - 1, size - 1), fill=color)
    d.rounded_rectangle((24 * s, 11 * s, 40 * s, 37 * s), radius=8 * s, fill="white")
    d.arc((17 * s, 20 * s, 47 * s, 45 * s), 0, 180, fill="white", width=w)
    d.line((32 * s, 45 * s, 32 * s, 52 * s), fill="white", width=w)
    d.line((24 * s, 52 * s, 40 * s, 52 * s), fill="white", width=w)
    return img


# ---------- app ----------

class App:
    def __init__(self):
        self.cfg = load_config()
        self.rec = Recorder()
        self.state = "idle"
        self.started = 0.0
        self.last_text = ""
        self.lock = threading.Lock()
        self.ui_calls = queue.Queue()  # callables run on the Tk thread
        self.hotkey_handle = None
        self.settings = None

        self.root = tk.Tk()
        self.root.withdraw()
        sv_ttk.set_theme("dark" if windows_dark_mode() else "light")
        # sv_ttk sets colors on <<ThemeChanged>>, which a withdrawn root never receives
        self.root.tk.call("configure_colors")
        families = set(tkfont.families())
        self.font = next((f for f in ("Vazirmatn", "IRANSansX", "Tahoma") if f in families), "Segoe UI")
        for name in tkfont.names():
            tkfont.nametofont(name).configure(family=self.font)
        # Tk ignores Ctrl+V/C/X/A while a Persian layout is active; map them by key code
        for cls in ("TEntry", "TCombobox", "TSpinbox"):
            self.root.bind_class(cls, "<Control-KeyPress>", self._layout_free_shortcuts, add="+")

        self.icons = {k: make_icon(c) for k, c in COLORS.items()}
        self.tray = pystray.Icon(APP_NAME, self.icons["idle"], "تایپ صوتی فارسی: آماده", menu=pystray.Menu(
            pystray.MenuItem(lambda _: "توقف ضبط" if self.state == "recording" else "شروع ضبط",
                             lambda: self.toggle()),
            pystray.MenuItem("تنظیمات…", lambda: self.on_ui(self.open_settings), default=True),
            pystray.MenuItem("کپی آخرین متن", lambda: pyperclip.copy(self.last_text),
                             enabled=lambda _: bool(self.last_text)),
            pystray.Menu.SEPARATOR,
            pystray.MenuItem("خروج", lambda: self.on_ui(self.quit)),
        ))

    @staticmethod
    def _layout_free_shortcuts(event):
        if event.keysym.lower() in ("v", "c", "x", "a"):
            return None  # Latin layout: Tk's own bindings handle it
        action = {86: "<<Paste>>", 67: "<<Copy>>", 88: "<<Cut>>", 65: "<<SelectAll>>"}.get(event.keycode)
        if action:
            event.widget.event_generate(action)
            return "break"
        return None

    # thread-safe bridge to Tk
    def on_ui(self, fn):
        self.ui_calls.put(fn)

    def _pump(self):
        while not self.ui_calls.empty():
            self.ui_calls.get_nowait()()
        self.root.after(100, self._pump)

    def set_state(self, state):
        self.state = state
        self.tray.icon = self.icons[state]
        self.tray.title = f"تایپ صوتی فارسی: {STATUS_TEXT[state]}"
        self.tray.update_menu()
        self.on_ui(lambda: self.settings and self.settings.refresh_status())

    def register_hotkey(self):
        self.unregister_hotkey()
        try:
            self.hotkey_handle = keyboard.add_hotkey(self.cfg["hotkey"], self.toggle, suppress=True)
        except ValueError:
            self.tray.notify(f"کلید میانبر نامعتبر است: {self.cfg['hotkey']}", APP_NAME)

    def unregister_hotkey(self):
        if self.hotkey_handle is not None:
            keyboard.remove_hotkey(self.hotkey_handle)
            self.hotkey_handle = None

    # recording flow
    def toggle(self):
        with self.lock:
            if self.state == "busy":
                return
            if self.state != "recording":
                if not self.cfg["api_key"]:
                    self.on_ui(self.open_settings)
                    return
                try:
                    self.rec.start(self.cfg["microphone"])
                except Exception as e:
                    self.fail(f"میکروفون باز نشد: {e}")
                    return
                self.started = time.time()
                self.set_state("recording")
                winsound.Beep(1000, 120)
            else:
                self.set_state("busy")
                threading.Thread(target=self.finish, daemon=True).start()

    def finish(self):
        try:
            samples = self.rec.stop()
            winsound.Beep(600, 120)
            seconds = len(samples) / SAMPLE_RATE
            if seconds < 0.5:
                print("too short, ignored")
                self.set_state("idle")
                return
            print(f"sending {seconds:.1f} s ...")
            text = to_persian_script(self.cfg, transcribe(self.cfg, to_wav(samples)))
            print("->", text or "(empty)")
            if text:
                self.last_text = text
                time.sleep(0.15)
                paste_text(text + " ")
            self.set_state("idle")
        except Exception as e:  # keep running after network/API errors
            self.fail(str(e))

    def fail(self, message):
        print("error:", message)
        self.set_state("error")
        winsound.Beep(300, 400)
        self.tray.notify(message[:200], "تایپ صوتی فارسی: خطا")
        threading.Timer(4, lambda: self.state == "error" and self.set_state("idle")).start()

    def watchdog(self):
        while True:
            time.sleep(1)
            if self.state == "recording" and time.time() - self.started > self.cfg["max_seconds"]:
                print("max length reached")
                self.toggle()

    # windows
    def open_settings(self):
        if self.settings:
            self.settings.deiconify()
            self.settings.lift()
            self.settings.focus_force()
        else:
            self.settings = SettingsWindow(self)

    def apply_settings(self, new_cfg, autostart):
        self.cfg.update(new_cfg)
        save_config(self.cfg)
        self.register_hotkey()
        if autostart != STARTUP_LNK.exists():
            set_autostart(autostart)

    def quit(self):
        self.tray.stop()
        keyboard.unhook_all()
        self.root.destroy()

    def run(self):
        print(f"Ready. Hotkey: {self.cfg['hotkey']}")
        self.tray.run_detached()
        self.register_hotkey()
        threading.Thread(target=self.watchdog, daemon=True).start()
        if not self.cfg["api_key"]:
            self.open_settings()
        self.root.after(100, self._pump)
        self.root.mainloop()


class SettingsWindow(tk.Toplevel):
    """Right-to-left settings form: labels in the right column, inputs on the left."""

    def __init__(self, app: App):
        super().__init__(app.root)
        self.app = app
        cfg = app.cfg
        self.title("تنظیمات تایپ صوتی فارسی")
        self.resizable(False, False)
        self._icon = ImageTk.PhotoImage(make_icon(COLORS["idle"], 32))
        self.iconphoto(False, self._icon)
        self.protocol("WM_DELETE_WINDOW", self.close)

        self.v_base = tk.StringVar(value=cfg["api_base"])
        self.v_key = tk.StringVar(value=cfg["api_key"])
        self.v_show = tk.BooleanVar(value=False)
        self.v_model = tk.StringVar(value=cfg["model"])
        self.v_lang = tk.StringVar(value=LANGUAGES.get(cfg["language"], cfg["language"]))
        self.v_fix = tk.StringVar(value=cfg["fix_model"] or OFF)
        self.v_mic = tk.StringVar(value=cfg["microphone"] or DEFAULT_MIC)
        self.v_hotkey = tk.StringVar(value=cfg["hotkey"])
        self.v_max = tk.IntVar(value=cfg["max_seconds"])
        self.v_auto = tk.BooleanVar(value=STARTUP_LNK.exists())
        self.v_conn = tk.StringVar()
        self.v_msg = tk.StringVar()

        outer = ttk.Frame(self, padding=20)
        outer.pack(fill="both", expand=True)

        # header
        head = ttk.Frame(outer)
        head.pack(fill="x", pady=(0, 14))
        self._big_icon = ImageTk.PhotoImage(make_icon(COLORS["idle"], 44))
        ttk.Label(head, image=self._big_icon).pack(side="right", padx=(0, 0))
        titles = ttk.Frame(head)
        titles.pack(side="right", padx=12)
        ttk.Label(titles, text="تایپ صوتی فارسی", font=(app.font, 16, "bold")).pack(anchor="e")
        sub = ttk.Frame(titles)
        sub.pack(anchor="e")
        # separate labels: Tk has no bidi paragraphs, mixed Persian/Latin text gets reordered
        self.status = ttk.Label(sub)
        self.status.pack(side="right")
        ttk.Label(sub, text="·").pack(side="right", padx=8)
        ttk.Label(sub, text="کلید میانبر").pack(side="right", padx=(0, 6))
        self.hotkey_label = ttk.Label(sub, foreground="#8B8D98")
        self.hotkey_label.pack(side="right")

        # connection
        card = self._card(outer, "اتصال")
        self._row(card, 0, "آدرس API", ttk.Entry(card, textvariable=self.v_base, width=44, justify="left"))
        key_box = ttk.Frame(card)
        self.key_entry = ttk.Entry(key_box, textvariable=self.v_key, show="•", width=34, justify="left")
        self.key_entry.pack(side="left", fill="x", expand=True)
        ttk.Checkbutton(key_box, text="نمایش", variable=self.v_show,
                        command=lambda: self.key_entry.configure(show="" if self.v_show.get() else "•")
                        ).pack(side="left", padx=(8, 0))
        self._row(card, 1, "کلید API", key_box)
        test_box = ttk.Frame(card)
        ttk.Button(test_box, text="آزمایش اتصال", command=self.test_connection).pack(side="left")
        ttk.Label(test_box, textvariable=self.v_conn).pack(side="left", padx=10)
        self._row(card, 2, "", test_box)

        # models
        card = self._card(outer, "مدل‌ها")
        self._row(card, 0, "مدل گفتار به متن",
                  ttk.Combobox(card, textvariable=self.v_model, values=STT_MODELS, width=42))
        self._row(card, 1, "زبان گفتار",
                  ttk.Combobox(card, textvariable=self.v_lang, values=list(LANGUAGES.values()),
                               state="readonly", width=42))
        self._row(card, 2, "اصلاح کلمه‌های لاتین",
                  ttk.Combobox(card, textvariable=self.v_fix, values=FIX_MODELS + [OFF], width=42))

        # recording
        card = self._card(outer, "ضبط")
        self._row(card, 0, "میکروفون",
                  ttk.Combobox(card, textvariable=self.v_mic, values=[DEFAULT_MIC] + input_devices(),
                               state="readonly", width=42))
        hk_box = ttk.Frame(card)
        ttk.Entry(hk_box, textvariable=self.v_hotkey, width=30, justify="left").pack(
            side="left", fill="x", expand=True)
        self.hk_btn = ttk.Button(hk_box, text="ثبت با کیبورد", command=self.capture_hotkey)
        self.hk_btn.pack(side="left", padx=(8, 0))
        self._row(card, 1, "کلید میانبر", hk_box)
        self._row(card, 2, "حداکثر مدت ضبط (ثانیه)",
                  ttk.Spinbox(card, from_=10, to=600, increment=10, textvariable=self.v_max, width=10))
        ttk.Checkbutton(card, text="اجرا با روشن شدن ویندوز", variable=self.v_auto,
                        style="Switch.TCheckbutton").grid(row=3, column=0, columnspan=2, sticky="e", pady=(8, 0))

        # last transcript
        card = self._card(outer, "آخرین متن")
        self.last = ttk.Label(card, wraplength=520, justify="right", anchor="e")
        self.last.grid(row=0, column=0, sticky="e")
        card.columnconfigure(0, weight=1)

        # footer
        foot = ttk.Frame(outer)
        foot.pack(fill="x", pady=(14, 0))
        ttk.Button(foot, text="ذخیره", style="Accent.TButton", width=12, command=self.save).pack(side="right")
        ttk.Button(foot, text="بستن", width=10, command=self.close).pack(side="right", padx=8)
        ttk.Label(foot, textvariable=self.v_msg).pack(side="left")

        self.refresh_status()
        self._dark_title_bar()
        self.update_idletasks()
        x = (self.winfo_screenwidth() - self.winfo_width()) // 2
        y = (self.winfo_screenheight() - self.winfo_height()) // 3
        self.geometry(f"+{x}+{y}")
        self.focus_force()

    def _card(self, parent, title):
        # plain frames: sv_ttk's card/labelframe interiors paint child labels with a light background
        ttk.Label(parent, text=title, font=(self.app.font, 11, "bold")).pack(anchor="e", pady=(10, 2))
        ttk.Separator(parent).pack(fill="x", pady=(0, 6))
        card = ttk.Frame(parent, padding=(4, 0))
        card.pack(fill="x")
        card.columnconfigure(0, weight=1)
        return card

    @staticmethod
    def _row(card, row, label, widget):
        ttk.Label(card, text=label).grid(row=row, column=1, sticky="e", padx=(12, 0), pady=5)
        widget.grid(row=row, column=0, sticky="ew", pady=5)

    def _dark_title_bar(self):
        if not windows_dark_mode():
            return
        self.update()
        hwnd = ctypes.windll.user32.GetParent(self.winfo_id())
        value = ctypes.c_int(1)
        ctypes.windll.dwmapi.DwmSetWindowAttribute(hwnd, 20, ctypes.byref(value), ctypes.sizeof(value))
        self.withdraw()  # redraw the frame so the dark title bar shows
        self.deiconify()

    def refresh_status(self):
        state = self.app.state
        self.status.configure(text=STATUS_TEXT[state], foreground=COLORS[state])
        self.hotkey_label.configure(text=self.app.cfg["hotkey"])
        self.last.configure(text=self.app.last_text or "هنوز چیزی تایپ نشده است.")

    def test_connection(self):
        self.v_conn.set("در حال بررسی…")
        base, key = self.v_base.get().strip().rstrip("/"), self.v_key.get().strip()

        def work():
            try:
                msg = "✓ " + check_connection(base, key)
            except Exception as e:
                msg = f"✗ {e}"[:80]
            self.app.on_ui(lambda: self.v_conn.set(msg))
        threading.Thread(target=work, daemon=True).start()

    def capture_hotkey(self):
        self.hk_btn.configure(text="کلیدها را بزنید…", state="disabled")
        self.app.unregister_hotkey()

        def work():
            combo = keyboard.read_hotkey(suppress=False)

            def done():
                self.v_hotkey.set(combo)
                self.hk_btn.configure(text="ثبت با کیبورد", state="normal")
                self.app.register_hotkey()
            self.app.on_ui(done)
        threading.Thread(target=work, daemon=True).start()

    def save(self):
        base = self.v_base.get().strip().rstrip("/")
        if not base.startswith(("http://", "https://")):
            self.v_msg.set("آدرس API باید با https:// شروع شود")
            return
        lang = next((code for code, name in LANGUAGES.items() if name == self.v_lang.get()), "fa")
        fix = self.v_fix.get().strip()
        mic = self.v_mic.get()
        new_cfg = {
            "api_base": base,
            "api_key": self.v_key.get().strip(),
            "model": self.v_model.get().strip() or DEFAULT_CONFIG["model"],
            "language": lang,
            "fix_model": "" if fix in ("", OFF) else fix,
            "hotkey": self.v_hotkey.get().strip() or DEFAULT_CONFIG["hotkey"],
            "microphone": "" if mic == DEFAULT_MIC else mic,
            "max_seconds": max(10, int(self.v_max.get() or 120)),
        }
        try:
            self.app.apply_settings(new_cfg, self.v_auto.get())
        except Exception as e:
            self.v_msg.set(f"ذخیره نشد: {e}"[:80])
            return
        self.close()

    def close(self):
        self.app.settings = None
        self.destroy()


def main():
    if sys.stdout is None:  # started with pythonw: keep messages in a log file
        sys.stdout = sys.stderr = open(APP_DIR / "dictation.log", "a", encoding="utf-8", buffering=1)
    # one instance only, so the hotkey is not registered twice
    global _mutex
    _mutex = ctypes.windll.kernel32.CreateMutexW(None, False, "PersianDictationSingleInstance")
    if ctypes.windll.kernel32.GetLastError() == 183:  # ERROR_ALREADY_EXISTS
        return
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(1)
    except OSError:
        pass
    App().run()


if __name__ == "__main__":
    main()
