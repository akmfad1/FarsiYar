"""Translation of the selected text and of a screen region (OCR)."""
import re
import threading
import time

from PySide6.QtCore import QBuffer, QIODevice, QObject, Signal
from PySide6.QtGui import QGuiApplication

from .api import chat, image_part, parse_json, translate_google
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

    def __init__(self, app):
        super().__init__()
        self.app = app
        self.req = 0
        self._popup = None
        self.overlays = []
        self.done.connect(lambda rid, res: rid == self.req and self.popup.show_result(res))
        self.failed.connect(lambda rid, msg: rid == self.req and self.popup.show_error(msg))
        self.selection_ready.connect(self._on_selection)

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
        self._run(lambda: translate(self.app.cfg, text, target))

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
