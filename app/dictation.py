"""Voice typing: record on the hotkey, transcribe, paste, keep the last 10 texts."""
import threading
import time

from PySide6.QtCore import QObject, Signal

from .api import to_persian_script, transcribe
from .audio import SAMPLE_RATE, Recorder, beep, to_wav
from .config import add_history, clear_history, load_history
from .winapi import paste_text

STATUS_TEXT = {"idle": "آماده", "recording": "در حال ضبط…", "busy": "در حال تبدیل…", "error": "خطا"}
COLORS = {"idle": "#2E9E8F", "recording": "#E5484D", "busy": "#F5A524", "error": "#8B8D98"}


class Dictation(QObject):
    """toggle() and cancel() block (a Bluetooth mic needs ~1 s to open); call them off the UI thread."""
    state_changed = Signal(str)
    history_changed = Signal()
    failed = Signal(str)
    need_settings = Signal()

    def __init__(self, app):
        super().__init__()
        self.app = app
        self.rec = Recorder()
        self.state = "idle"
        self.started = 0.0
        self.lock = threading.Lock()
        self.history = load_history()

    @property
    def cfg(self):
        return self.app.cfg

    def set_state(self, state):
        self.state = state
        self.state_changed.emit(state)

    def toggle(self):
        with self.lock:
            if self.state == "busy":
                return
            if self.state == "recording":
                self.set_state("busy")
            elif not self.cfg["api_key"]:
                self.need_settings.emit()
                return
            else:
                try:
                    self.rec.start(self.cfg["microphone"])
                except Exception as e:
                    self.fail(f"میکروفون باز نشد: {e}")
                    return
                self.started = time.time()
                self.set_state("recording")
                beep(self.cfg, 1000, 120)
                return
        self._finish()

    def cancel(self):
        with self.lock:
            if self.state == "recording":
                self.rec.stop()
                self.set_state("idle")
                beep(self.cfg, 400, 150)

    def _finish(self):
        try:
            samples = self.rec.stop()
            beep(self.cfg, 600, 120)
            seconds = len(samples) / SAMPLE_RATE
            if seconds < 0.5:
                print("too short, ignored")
                self.set_state("idle")
                return
            print(f"sending {seconds:.1f} s ...")
            text = to_persian_script(self.cfg, transcribe(self.cfg, to_wav(samples)))
            print("->", text or "(empty)")
            if text:
                add_history(self.history, text)
                self.history_changed.emit()
                time.sleep(0.15)
                paste_text(text + " ")
            self.set_state("idle")
        except Exception as e:  # keep running after network/API errors
            self.fail(str(e))

    def fail(self, message):
        print("error:", message)
        self.set_state("error")  # the app returns to "idle" after a few seconds
        beep(self.cfg, 300, 400)
        self.failed.emit(message[:200])

    def too_long(self):
        return self.state == "recording" and time.time() - self.started > self.cfg["max_seconds"]

    def clear_history(self):
        clear_history(self.history)
        self.history_changed.emit()
