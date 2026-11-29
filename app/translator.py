"""Translation, rewriting and reading aloud of the selected text, and OCR of a screen region."""
import re
import tempfile
import threading
import time
from pathlib import Path

from PySide6.QtCore import QBuffer, QIODevice, QObject, QUrl, Signal
from PySide6.QtGui import QCursor, QGuiApplication
from PySide6.QtWidgets import QMenu, QToolTip

from .api import chat, image_part, parse_json, speech, translate_google
from .config import TRANSLATIONS_PATH, add_history, clear_history, load_history
from .winapi import copy_selection, foreground, paste_text, set_foreground

TARGET_LANGS = {  # code: (Persian name, English name for the prompt); codes are Google's
    "fa": ("فارسی", "Persian"), "en": ("انگلیسی", "English"), "ar": ("عربی", "Arabic"),
    "de": ("آلمانی", "German"), "fr": ("فرانسوی", "French"), "es": ("اسپانیایی", "Spanish"),
    "it": ("ایتالیایی", "Italian"), "ru": ("روسی", "Russian"), "tr": ("ترکی", "Turkish"),
    "zh-CN": ("چینی", "Simplified Chinese"), "ja": ("ژاپنی", "Japanese"),
}
ARABIC_SCRIPT = re.compile(r"[؀-ۿ]")
LATIN = re.compile(r"[A-Za-z]")

TRANSLATE_PROMPT = ("You are a professional translator. Translate the user's text into {lang}. Keep the "
                    "meaning, tone, formatting and line breaks. Reply with the translation only.")
DICT_PROMPT = (
    "You are a bilingual dictionary. The user gives a word or a short phrase. Reply with JSON only: "
    '{"translation": "<best LANG equivalent>", "meanings": [{"pos": "<part of speech, written in LANG>", '
    '"items": ["<LANG meaning>"]}], "example": {"source": "<short example sentence in the original '
    'language>", "target": "<its LANG translation>"}}. At most 3 parts of speech, 4 meanings each.')
OCR_PROMPT = (
    "Read all text in the image exactly as written, keeping line breaks. Then translate it into FA_TARGET "
    "if the text is Persian, otherwise into OTHER_TARGET. Reply with JSON only: "
    '{"text": "<text in the image>", "persian": <true or false>, "translation": "<translation>"}. '
    "If the image has no text, use empty strings.")

KEEP = " Keep the meaning, the language and the line breaks. Reply with the resulting text only."
REWRITES = {  # menu title, instruction for the model
    "fix": ("درست‌نویسی", "Fix spelling, typos, grammar and punctuation of the user's text. If it is Persian, also "
                          "use the half-space (ZWNJ) where needed (e.g. می‌شود، کتاب‌ها), Persian ی and ک instead "
                          "of Arabic ي and ك, and Persian punctuation (، ؛ ؟)." + KEEP),
    "formal": ("رسمی‌تر", "Rewrite the user's text in a formal, polite tone." + KEEP),
    "friendly": ("دوستانه‌تر", "Rewrite the user's text in a warm, casual, friendly tone." + KEEP),
    "shorter": ("کوتاه‌تر", "Rewrite the user's text more concisely, keeping every important point." + KEEP),
    "finglish": ("فینگلیش به فارسی", "The user's text is Persian written in Latin letters (Finglish), e.g. "
                                     "'salam khoobi?' -> 'سلام خوبی؟'. Write it in Persian script with correct "
                                     "spelling, half-spaces and punctuation. Keep real English words (names, "
                                     "technical terms) as they are. Keep the line breaks. Reply with the Persian "
                                     "text only."),
}


def is_rtl(text) -> bool:
    """Mostly Persian/Arabic script (decides direction of text and translation)."""
    n = len(ARABIC_SCRIPT.findall(text))
    return n > 0 and n >= len(LATIN.findall(text))


def target_for(cfg, text) -> str:
    return cfg["target_for_persian"] if is_rtl(text) else cfg["target_for_other"]


def _result(translation, engine, target, **extra):
    return {"translation": translation, "engine": engine, "target": target, **extra}


def translate(cfg, text, target) -> dict:
    """{'translation', 'engine', 'target'[, 'dictionary']}; the AI model first, Google as fallback."""
    lang = TARGET_LANGS[target][1]
    if cfg["translate_engine"] == "llm" and cfg["api_key"]:
        try:
            if cfg["dictionary"] and len(text.split()) <= 2 and len(text) <= 40:
                d = parse_json(chat(cfg, cfg["translate_model"], DICT_PROMPT.replace("LANG", lang), text))
                return _result(d.get("translation", ""), "llm", target, dictionary=d)
            out = chat(cfg, cfg["translate_model"], TRANSLATE_PROMPT.format(lang=lang), text, max_tokens=4000)
            return _result(out, "llm", target)
        except Exception as e:
            print("AI translation failed, using Google:", e)
    return _result(translate_google(text, target), "google", target)


def ocr(cfg, png: bytes) -> dict:
    prompt = (OCR_PROMPT.replace("FA_TARGET", TARGET_LANGS[cfg["target_for_persian"]][1])
              .replace("OTHER_TARGET", TARGET_LANGS[cfg["target_for_other"]][1]))
    d = parse_json(chat(cfg, cfg["ocr_model"], prompt,
                        [{"type": "text", "text": "Read and translate the text in this image."}, image_part(png)],
                        max_tokens=4000, timeout=60))
    target = cfg["target_for_persian"] if d.get("persian") else cfg["target_for_other"]
    return _result(d.get("translation", ""), "llm", target, source=d.get("text", ""))


class Translator(QObject):
    """Runs requests in threads; only the newest request's answer reaches the popup."""
    done = Signal(int, dict)
    failed = Signal(int, str)
    selection_ready = Signal(object, str)
    menu_ready = Signal(object, str)
    notice = Signal(str)
    audio_ready = Signal(bytes)
    speak_req = Signal(str)
    history_changed = Signal()

    def __init__(self, app):
        super().__init__()
        self.app = app
        self.req = 0
        self._popup = None
        self.overlays = []
        self.history = load_history(TRANSLATIONS_PATH)
        self.player = None
        self.audio = {}  # text -> mp3, so replaying costs nothing
        self.done.connect(self._on_done)
        self.failed.connect(lambda rid, msg: rid == self.req and self.popup.show_error(msg))
        self.selection_ready.connect(self._on_selection)
        self.menu_ready.connect(self._show_menu)
        self.notice.connect(app.notify)
        self.audio_ready.connect(self._play)
        self.speak_req.connect(self.speak)

    def _on_done(self, rid, res):
        text = res.get("input") or res.get("source")
        if text and res["translation"]:
            add_history(self.history, text, TRANSLATIONS_PATH, translation=res["translation"])
            self.history_changed.emit()
        if rid == self.req:
            self.popup.show_result(res)

    def clear_history(self):
        clear_history(self.history, TRANSLATIONS_PATH)
        self.history_changed.emit()

    @property
    def popup(self):
        if self._popup is None:
            from .ui.popup import TranslationPopup
            self._popup = TranslationPopup(self)
        return self._popup

    def _run(self, job):
        self.req += 1
        rid = self.req

        def work():
            try:
                self.done.emit(rid, job())
            except Exception as e:
                print("translation error:", e)
                self.failed.emit(rid, str(e)[:200])
        threading.Thread(target=work, daemon=True).start()

    def request(self, text, target):
        self._run(lambda: {**translate(self.app.cfg, text, target), "input": text})

    def translate_selection(self):
        """Hotkey; blocks on the clipboard, so it runs on a worker thread."""
        hwnd = foreground()[0]
        self.selection_ready.emit(hwnd, copy_selection().strip())

    def _on_selection(self, hwnd, text):
        if not text:
            self.app.notify("متنی انتخاب نشده است.")
            return
        self.popup.open(text, hwnd)
        self.request(text, target_for(self.app.cfg, text))

    def _translate_for_replace(self, text) -> str:
        """Worker thread; the result also goes to the history (-1 is never the popup's request)."""
        res = translate(self.app.cfg, text, target_for(self.app.cfg, text))
        self.done.emit(-1, {**res, "input": text})
        return res["translation"]

    def translate_replace(self):
        """Hotkey (worker thread): put the translation in place of the selected text."""
        hwnd, text = foreground()[0], copy_selection().strip()
        if not text:
            self.notice.emit("متنی انتخاب نشده است.")
            return
        out = self._translate_for_replace(text)
        if out:
            self.replace(hwnd, out)

    def text_menu(self):
        """Hotkey (worker thread): menu of rewrites for the selected text."""
        hwnd = foreground()[0]
        self.menu_ready.emit(hwnd, copy_selection().strip())

    def _show_menu(self, hwnd, text):
        if not text:
            self.app.notify("متنی انتخاب نشده است.")
            return
        menu = QMenu()
        for kind, (title, _) in REWRITES.items():
            menu.addAction(title).setData(kind)
        menu.addSeparator()
        menu.addAction("ترجمه و جایگزینی").setData("translate")
        menu.addAction("خواندن با صدا").setData("speak")
        menu.aboutToShow.connect(lambda: set_foreground(int(menu.winId())))
        action = menu.exec(QCursor.pos())
        set_foreground(hwnd)
        if not action:
            return
        kind = action.data()
        if kind == "speak":
            self.speak(text)
            return
        if kind != "translate" and not self.app.cfg["api_key"]:
            self.app.notify("برای ویرایش متن کلید API لازم است.")
            return
        QToolTip.showText(QCursor.pos(), "در حال انجام…")

        def work():
            try:
                if kind == "translate":
                    out = self._translate_for_replace(text)
                else:
                    out = chat(self.app.cfg, self.app.cfg["translate_model"], REWRITES[kind][1], text,
                               max_tokens=4000)
                if out:
                    self.replace(hwnd, out)
            except Exception as e:
                print("rewrite error:", e)
                self.notice.emit(f"انجام نشد: {str(e)[:150]}")
        threading.Thread(target=work, daemon=True).start()

    def speak_selection(self):
        """Worker thread: read the selected text aloud."""
        text = copy_selection().strip()
        if text:
            self.speak_req.emit(text)
        else:
            self.notice.emit("متنی انتخاب نشده است.")

    def speak(self, text):
        """Read the text aloud (UI thread); the audio is fetched on a worker thread."""
        text = text.strip()[:2000]
        if not text:
            return
        if not self.app.cfg["api_key"]:
            self.app.notify("برای خواندن با صدا کلید API لازم است.")
            return
        if text in self.audio:
            self._play(self.audio[text])
            return

        def work():
            try:
                self.audio[text] = speech(self.app.cfg, text)
                self.audio_ready.emit(self.audio[text])
            except Exception as e:
                print("speech error:", e)
                self.notice.emit(f"خواندن با صدا انجام نشد: {str(e)[:150]}")
        threading.Thread(target=work, daemon=True).start()

    def _play(self, mp3):
        from PySide6.QtMultimedia import QAudioOutput, QMediaPlayer
        if self.player is None:
            self.player = QMediaPlayer()
            self.player.setAudioOutput(QAudioOutput(self.player))
        self.player.stop()
        self.player.setSource(QUrl())  # release the file before overwriting it
        path = Path(tempfile.gettempdir()) / "persian_assistant_speech.mp3"
        path.write_bytes(mp3)
        self.player.setSource(QUrl.fromLocalFile(str(path)))
        self.player.play()

    # tray / hotkeys on the UI thread
    def open_window(self):
        self.popup.open("", None)

    def start_ocr(self):
        if not self.app.cfg["api_key"]:
            self.app.notify("برای OCR کلید API لازم است.")
            return
        from .ui.popup import OcrOverlay
        self.close_overlays()
        self.overlays = [OcrOverlay(screen, self._on_region) for screen in QGuiApplication.screens()]

    def close_overlays(self):
        for o in self.overlays:
            o.close()
            o.deleteLater()
        self.overlays = []

    def _on_region(self, image):
        self.close_overlays()
        if image is None:
            return
        buf = QBuffer()
        buf.open(QIODevice.WriteOnly)
        image.save(buf, "PNG")
        png = bytes(buf.data())
        self.popup.open("", None, ocr=True)
        self._run(lambda: ocr(self.app.cfg, png))

    def replace(self, hwnd, text):
        """Paste the translation over the selection in the window it came from."""
        set_foreground(hwnd)

        def work():
            time.sleep(0.15)
            paste_text(text)
        threading.Thread(target=work, daemon=True).start()
