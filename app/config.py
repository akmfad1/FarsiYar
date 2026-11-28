"""Settings (config.json) and the recent-transcripts list (history.json)."""
import copy
import json
import time
from pathlib import Path

APP_NAME = "Persian Assistant"
APP_TITLE = "دستیار فارسی"
APP_DIR = Path(__file__).resolve().parent.parent
CONFIG_PATH = APP_DIR / "config.json"
HISTORY_PATH = APP_DIR / "history.json"
LOG_PATH = APP_DIR / "last_response.json"
DATA_DIR = APP_DIR / "data"
HISTORY_SIZE = 10

DEFAULT_HOTKEYS = {
    "dictate": "ctrl+alt+space",
    "translate": "ctrl+alt+t",
    "ocr": "ctrl+alt+o",
    "convert_word": "pause",
    "convert_line": "shift+pause",
    "convert_selection": "scrolllock",
    "translate_window": "",
    "toggle_hotkeys": "",
}
DEFAULT_CONFIG = {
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
    "layouts": [],  # two layout handles as hex strings; [] = first two installed
    "switch_layout": True,
    "autoswitch": False,
    "autoswitch_min": 3,
    "autoswitch_ignore": [],
    "excluded_apps": [],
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


def load_history():
    try:
        return json.loads(HISTORY_PATH.read_text(encoding="utf-8"))[:HISTORY_SIZE]
    except (OSError, ValueError):
        return []


def add_history(items, text):
    items.insert(0, {"text": text, "time": time.strftime("%Y-%m-%d %H:%M")})
    del items[HISTORY_SIZE:]
    HISTORY_PATH.write_text(json.dumps(items, indent=1, ensure_ascii=False), encoding="utf-8")


def clear_history(items):
    items.clear()
    HISTORY_PATH.unlink(missing_ok=True)
