"""Settings (config.json) and the recent-text lists (history.json, translations.json)."""
import copy
import json
import sys
import time
from pathlib import Path

APP_NAME = "FarsiYar"
APP_TITLE = "فارسی‌یار"
APP_VERSION = "1.2.2"  # a release is tagged v<APP_VERSION>
FROZEN = getattr(sys, "frozen", False)  # running as the PyInstaller exe
# APP_DIR: user files (settings, history, log); next to the exe when frozen
APP_DIR = Path(sys.executable).parent if FROZEN else Path(__file__).resolve().parent.parent
# RES_DIR: read-only files shipped with the app (word lists, style sheet)
RES_DIR = Path(sys._MEIPASS) if FROZEN else APP_DIR
CONFIG_PATH = APP_DIR / "config.json"
HISTORY_PATH = APP_DIR / "history.json"
TRANSLATIONS_PATH = APP_DIR / "translations.json"
LOG_PATH = APP_DIR / "last_response.json"
ICON_PATH = APP_DIR / "app.ico"  # written at start from the drawn icon
DATA_DIR = RES_DIR / "data"
HISTORY_SIZE = 10

DEFAULT_HOTKEYS = {
    "dictate": "ctrl+alt+space",
    "translate": "ctrl+alt+t",
    "ocr": "ctrl+alt+o",
    "convert_word": "pause",
    "convert_line": "shift+pause",
    "convert_selection": "scrolllock",
    "fix_line": "alt+pause",
    "translate_window": "",
    "translate_replace": "ctrl+alt+r",
    "text_menu": "ctrl+alt+e",
    "dates": "",
    "toggle_hotkeys": "",
}
# feature switch -> the hotkeys it owns (off: they are not registered)
FEATURE_HOTKEYS = {
    "dictation_on": ("dictate",),
    "translate_on": ("translate", "translate_window", "translate_replace"),
    "ocr_on": ("ocr",),
    "text_menu_on": ("text_menu",),
    "selection_bar": (),
    "layout_on": ("convert_word", "convert_line", "convert_selection", "fix_line"),
    "autoswitch": (),
    "snippets_on": (),
}
DEFAULT_CONFIG = {
    **{key: True for key in FEATURE_HOTKEYS},
    "api_base": "https://api.hormouz.net/v1",
    "api_key": "",
    "model": "elevenlabs/scribe-v2",
    "language": "fa",
    "fix_latin": True,
    "fix_model": "google/gemini-3.1-flash-lite",
    "beep": True,
    "indicator": True,
    "microphone": "",  # "" = Windows default
    "max_seconds": 120,
    "translate_engine": "llm",  # "llm" (Hormouz) or "google"
    "translate_model": "google/gemini-3.1-flash-lite",
    "ocr_model": "google/gemini-3.1-flash-lite",
    "target_for_persian": "en",
    "target_for_other": "fa",
    "dictionary": True,
    "tts_model": "openai/gpt-4o-mini-tts",
    "layouts": [],  # two layout handles as hex strings; [] = first two installed
    "switch_layout": True,
    "spell_ai": True,  # the line fix also corrects spelling and typos with fix_model
    "autoswitch": False,
    "autoswitch_min": 3,
    "autoswitch_ignore": [],
    "excluded_apps": [],
    "snippets": {},  # abbreviation -> text; typed abbreviation + space is replaced
    "theme": "auto",  # auto | light | dark
    "hotkeys": DEFAULT_HOTKEYS,
}


def load_config():
    saved = json.loads(CONFIG_PATH.read_text(encoding="utf-8")) if CONFIG_PATH.exists() else {}
    # settings of the dictation-only version
    if "hotkey" in saved:
        saved.setdefault("hotkeys", {})["dictate"] = saved.pop("hotkey")
    if saved.get("fix_model") == "":
        saved["fix_latin"] = False
        del saved["fix_model"]
    cfg = copy.deepcopy(DEFAULT_CONFIG)
    cfg.update(saved)
    cfg["hotkeys"] = {**DEFAULT_HOTKEYS, **saved.get("hotkeys", {})}
    return cfg


def save_config(cfg):
    CONFIG_PATH.write_text(json.dumps(cfg, indent=2, ensure_ascii=False), encoding="utf-8")


def load_history(path=HISTORY_PATH):
    try:
        return json.loads(path.read_text(encoding="utf-8"))[:HISTORY_SIZE]
    except (OSError, ValueError):
        return []


def add_history(items, text, path=HISTORY_PATH, **extra):
    items.insert(0, {"text": text, **extra, "time": time.strftime("%Y-%m-%d %H:%M")})
    del items[HISTORY_SIZE:]
    path.write_text(json.dumps(items, indent=1, ensure_ascii=False), encoding="utf-8")


def clear_history(items, path=HISTORY_PATH):
    items.clear()
    path.unlink(missing_ok=True)
