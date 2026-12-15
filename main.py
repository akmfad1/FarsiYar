"""FarsiYar (فارسی‌یار): voice typing, translation and keyboard-layout fixing from the tray.

Hotkeys: dictation, translate the selected text, read text from the screen (OCR), and retype the
last word/line/selection with the other keyboard layout. All are set in the settings window.
"""
import ctypes
import sys
import threading

from PySide6.QtCore import QObject, Qt, QTimer, Signal
from PySide6.QtGui import QFont, QFontDatabase
from PySide6.QtWidgets import QApplication, QMenu, QStyleFactory, QSystemTrayIcon

from app.api import new_release
from app.config import APP_DIR, APP_TITLE, FEATURE_HOTKEYS, ICON_PATH, RES_DIR, load_config, save_config
from app.dictation import COLORS, STATUS_TEXT, Dictation
from app.hotkeys import HotkeyManager, KeyboardHook, display
from app.layoutfix import LayoutFixer
from app.translator import Translator
from app.ui.selbar import SelectionBar
from app.ui.widgets import RecordingIndicator, app_icon, copy_text
from app.winapi import keyboard_layouts

QSS = (RES_DIR / "app" / "ui" / "style.qss").read_text(encoding="utf-8")


def threaded(fn):
    """Hotkey/menu handler that runs `fn` off the UI thread (for actions that block)."""
    return lambda: threading.Thread(target=fn, daemon=True).start()


class App(QObject):
    cfg_changed = Signal(list)  # names of the changed settings
    update_found = Signal(str)  # version of a newer release

    def __init__(self, qapp):
        super().__init__()
        self.qapp = qapp
        self.cfg = load_config()
        self.paused = False      # "pause all hotkeys" from the tray
        self.suspended = False   # while a hotkey box in settings is being edited
        self.hotkey_errors = {}
        self.settings = None
        self._pair = None

        self.hotkeys = HotkeyManager()
        self.dictation = Dictation(self)
        self.translator = Translator(self)
        self.layout = LayoutFixer(self)
        self.indicator = RecordingIndicator(self.dictation)
        self.selbar = SelectionBar(self)
        self.hook = KeyboardHook(self.on_key, self.on_mouse)
        self.actions = {
            "dictate": threaded(self.dictation.toggle),
            "cancel": threaded(self.dictation.cancel),
            "translate": threaded(self.translator.translate_selection),
            "ocr": self.translator.start_ocr,
            "translate_window": self.translator.open_window,
            "translate_replace": threaded(self.translator.translate_replace),
            "text_menu": threaded(self.translator.text_menu),
            "speak": threaded(self.translator.speak_selection),
            "convert_word": threaded(self.layout.convert),
            "convert_line": threaded(lambda: self.layout.convert(whole_line=True)),
            "convert_selection": threaded(self.layout.convert_selection),
            "fix_line": threaded(self.layout.fix_line),
            "dates": lambda: self.open_settings("تبدیل تاریخ"),
            "toggle_hotkeys": self.toggle_paused,
        }
        self.tray = Tray(self)
        self.hotkeys.triggered.connect(lambda name: self.actions[name]())
        self.dictation.state_changed.connect(self.on_state)
        self.dictation.failed.connect(lambda msg: self.notify(msg, "خطا"))
        self.dictation.need_settings.connect(lambda: self.open_settings("عمومی"))
        self.max_timer = QTimer(self, interval=1000,
                                timeout=lambda: self.dictation.too_long() and self.actions["dictate"]())
        self.max_timer.start()

        self.apply_theme()
        self.register_hotkeys()
        if self.hotkey_errors:
            names = "، ".join(display(self.cfg["hotkeys"][n]) for n in self.hotkey_errors)
            self.notify(f"این میانبرها ثبت نشدند: {names}")
        self.layout.start()
        self.hook.start()
        print("Ready. Hotkeys:", self.cfg["hotkeys"])
        self.update_found.connect(lambda v: self.notify(f"نسخه {v} منتشر شده است. از صفحه «عمومی» دریافت کنید."))
        threaded(self.check_update)()
        if not self.cfg["api_key"]:
            self.open_settings("عمومی")

    def check_update(self):  # worker thread; silent when offline or up to date
        try:
            release = new_release()
        except Exception as e:
            print("update check failed:", e)
            return
        if release:
            self.update_found.emit(release[0])

    # ---------- settings ----------

    def set_cfg(self, **changes):
        self.cfg.update(changes)
        save_config(self.cfg)
        if "hotkeys" in changes or changes.keys() & FEATURE_HOTKEYS.keys():
            self.register_hotkeys()
        if "theme" in changes:
            self.apply_theme()
        if "layouts" in changes:
            self._pair = None
        self.cfg_changed.emit(list(changes))

    def apply_theme(self):
        scheme = {"light": Qt.ColorScheme.Light, "dark": Qt.ColorScheme.Dark}.get(self.cfg["theme"],
                                                                               Qt.ColorScheme.Unknown)
        self.qapp.styleHints().setColorScheme(scheme)
        # with a style sheet the windows11 style gives lists and menus the system font (Segoe UI 9)
        family = self.qapp.font().family()
        font = f'QAbstractItemView, QMenu, QToolTip {{ font-family: "{family}"; font-size: 10pt; }}\n'
        self.qapp.setStyleSheet(font + QSS)  # also re-resolves palette() colors

    def layout_pair(self):
        """The two keyboard layouts to convert between (settings, else the first two installed)."""
        if self._pair is None:
            installed = keyboard_layouts()
            chosen = [int(h, 16) for h in self.cfg["layouts"] if int(h, 16) in installed]
            ok = len(chosen) == 2 and chosen[0] != chosen[1]
            self._pair = tuple(chosen) if ok else tuple((installed + installed)[:2])
        return self._pair

    # ---------- hotkeys and the keyboard/mouse hook ----------

    def on_key(self, vk, down):  # hook thread
        if down:
            self.selbar.on_key()
        self.layout.on_key(vk, down)

    def on_mouse(self, msg, x, y):  # hook thread
        self.layout.on_mouse(msg, x, y)
        self.selbar.on_mouse(msg, x, y)

    def register_hotkeys(self):
        if self.suspended:
            bindings = {}
        elif self.paused:
            bindings = {"toggle_hotkeys": self.cfg["hotkeys"]["toggle_hotkeys"]}
        else:
            off = {name for key, names in FEATURE_HOTKEYS.items() if not self.cfg[key] for name in names}
            bindings = {name: combo for name, combo in self.cfg["hotkeys"].items() if name not in off}
        if self.dictation.state == "recording":
            bindings["cancel"] = "esc"  # only while recording, so other apps keep their Esc
        errors = self.hotkeys.set_all(bindings)
        if not self.suspended:
            self.hotkey_errors = errors

    def suspend_hotkeys(self, on):
        self.suspended = on
        self.register_hotkeys()

    def toggle_paused(self):
        self.paused = not self.paused
        self.register_hotkeys()
        self.notify("میانبرها متوقف شدند." if self.paused else "میانبرها دوباره فعال شدند.")
        self.cfg_changed.emit(["hotkeys"])

    def on_state(self, state):
        self.tray.set_state(state)
        self.indicator.show_state(state, self.cfg["indicator"])
        if (state == "recording") != ("cancel" in self.hotkeys.names.values()):
            self.register_hotkeys()
        if state == "error":
            QTimer.singleShot(4000, lambda: self.dictation.state == "error" and self.dictation.set_state("idle"))

    # ---------- windows ----------

    def notify(self, message, title=""):
        self.tray.showMessage(f"{APP_TITLE}: {title}" if title else APP_TITLE, message,
                              QSystemTrayIcon.Information, 4000)

    def open_settings(self, page=None):
        if self.settings is None:
            from app.ui.settings import SettingsWindow
            self.settings = SettingsWindow(self)
        if page:
            self.settings.show_page(page)
        self.settings.showNormal()
        self.settings.raise_()
        self.settings.activateWindow()

    def quit(self):
        self.tray.hide()
        self.qapp.quit()


class Tray(QSystemTrayIcon):
    TOGGLES = (("fix_latin", "اصلاح کلمه‌های لاتین"), ("beep", "بوق شروع و پایان ضبط"),
               ("autoswitch", "تشخیص خودکار چیدمان"))

    def __init__(self, app):
        super().__init__()
        self.app = app
        self.icons = {state: app_icon(state) for state in COLORS}
        self.menu = QMenu()
        self.rec_action = self._add("شروع ضبط", app.actions["dictate"])
        self._add("پنجره ترجمه", app.translator.open_window)
        self._add("خواندن متن از صفحه (OCR)", app.translator.start_ocr)
        self._add("تبدیل تاریخ", app.actions["dates"])
        self.recent = self.menu.addMenu("متن‌های اخیر")
        self.menu.addSeparator()
        self.checks = {}
        for key, title in self.TOGGLES:
            action = self.menu.addAction(title)
            action.setCheckable(True)
            action.toggled.connect(lambda on, k=key: self.app.set_cfg(**{k: on}))
            self.checks[key] = action
        self.pause_action = self._add("توقف همه میانبرها", app.toggle_paused)
        self.pause_action.setCheckable(True)
        self.menu.addSeparator()
        self._add("تنظیمات…", app.open_settings)
        self._add("خروج", app.quit)
        self.setContextMenu(self.menu)
        self.activated.connect(lambda reason: reason == QSystemTrayIcon.Trigger and app.open_settings())
        app.cfg_changed.connect(self.sync)
        app.dictation.history_changed.connect(self.fill_recent)
        self.sync()
        self.fill_recent()
        self.set_state("idle")
        self.show()

    def _add(self, title, fn, menu=None):
        action = (menu or self.menu).addAction(title)
        action.triggered.connect(lambda: fn())
        return action

    def sync(self, *_):
        for key, action in self.checks.items():
            action.blockSignals(True)
            action.setChecked(bool(self.app.cfg[key]))
            action.blockSignals(False)
        self.pause_action.setChecked(self.app.paused)

    def fill_recent(self):
        self.recent.clear()
        items = self.app.dictation.history
        if not items:
            self.recent.addAction("هنوز متنی نیست").setEnabled(False)
        for entry in items:
            text = entry["text"]
            label = text if len(text) <= 60 else text[:57] + "…"
            self._add(label, lambda t=text: copy_text(t), self.recent)

    def set_state(self, state):
        self.setIcon(self.icons[state])
        self.setToolTip(f"{APP_TITLE}: {STATUS_TEXT[state]}")
        self.rec_action.setText("توقف ضبط" if state == "recording" else "شروع ضبط")


def main():
    if sys.stdout is None:  # started with pythonw: keep messages in a log file
        sys.stdout = sys.stderr = open(APP_DIR / "app.log", "a", encoding="utf-8", buffering=1)
    else:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    # one instance only, so the hotkeys are not registered twice
    mutex = ctypes.windll.kernel32.CreateMutexW(None, False, "FarsiYarSingleInstance")
    if ctypes.windll.kernel32.GetLastError() == 183:  # ERROR_ALREADY_EXISTS
        return
    # own taskbar identity, so Windows shows our icon instead of Python's
    ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("FarsiYar")
    qapp = QApplication(sys.argv)
    qapp.setQuitOnLastWindowClosed(False)
    qapp.setLayoutDirection(Qt.RightToLeft)
    if "windows11" in [s.lower() for s in QStyleFactory.keys()]:
        qapp.setStyle("windows11")
    families = set(QFontDatabase.families())
    qapp.setFont(QFont(next((f for f in ("Vazirmatn", "Tahoma") if f in families), "Segoe UI"), 10))
    qapp.setWindowIcon(app_icon())
    app_icon().pixmap(256).save(str(ICON_PATH))  # for the Startup shortcut
    app = App(qapp)
    code = qapp.exec()
    del app, mutex
    sys.exit(code)


if __name__ == "__main__":
    main()
