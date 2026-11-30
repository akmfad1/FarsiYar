"""Hormouz API (OpenAI-compatible) and the free Google Translate endpoint."""
import base64
import json
import re

import requests

from .config import APP_VERSION, LOG_PATH

RELEASE_URL = "https://api.github.com/repos/akmfad1/FarsiYar/releases/latest"


def _auth(key):
    return {"Authorization": f"Bearer {key}"}


def transcribe(cfg, wav_bytes: bytes) -> str:
    body = {"model": cfg["model"],
            "input_audio": {"data": base64.b64encode(wav_bytes).decode(), "format": "wav"}}
    if cfg["language"]:
        body["language"] = cfg["language"]
    r = requests.post(f"{cfg['api_base']}/audio/transcriptions", headers=_auth(cfg["api_key"]),
                      json=body, timeout=120)
    LOG_PATH.write_text(r.text, encoding="utf-8")
    if not r.ok:
        raise RuntimeError(f"HTTP {r.status_code}: {r.text[:200]}")
    # drop audio-event tags such as "[صدای محیط]"
    return re.sub(r"\[[^\]]*\]", "", r.json().get("text", "")).strip()


def chat(cfg, model, system, user, max_tokens=1500, timeout=30) -> str:
    """One chat completion; `user` is a string or a list of content parts (text, image_url)."""
    r = requests.post(
        f"{cfg['api_base']}/chat/completions", headers=_auth(cfg["api_key"]), timeout=timeout,
        json={"model": model, "temperature": 0, "max_tokens": max_tokens,
              "messages": [{"role": "system", "content": system},
                           {"role": "user", "content": user}]})
    if not r.ok:
        raise RuntimeError(f"HTTP {r.status_code}: {r.text[:200]}")
    return (r.json()["choices"][0]["message"]["content"] or "").strip()


def parse_json(text: str) -> dict:
    """JSON object from a model reply, tolerating ```json fences and text around it."""
    m = re.search(r"\{.*\}", text, re.S)
    if not m:
        raise ValueError("no JSON in reply")
    return json.loads(m.group(0))


def image_part(png: bytes) -> dict:
    return {"type": "image_url",
            "image_url": {"url": "data:image/png;base64," + base64.b64encode(png).decode()}}


FIX_PROMPT = (
    "You fix Persian speech-to-text output. Some Persian words (often loanwords) came out in Latin "
    "letters. Rewrite every Latin-letter word in Persian script, the way a Persian speaker says and "
    "writes it (e.g. Test -> تست, type -> تایپ, Python -> پایتون). Do not change, add, translate or "
    "remove anything else. Reply with the corrected text only.")


def to_persian_script(cfg, text: str) -> str:
    """Rewrite Latin-letter words in Persian script; keep the original text if anything fails."""
    if not cfg["fix_latin"] or not cfg["fix_model"] or not re.search(r"[A-Za-z]", text):
        return text
    try:
        return chat(cfg, cfg["fix_model"], FIX_PROMPT, text) or text
    except Exception as e:
        print("persian-script fix failed:", e)
        return text


def check_connection(api_base, api_key) -> str:
    """Free call (model list) to validate the address and key."""
    r = requests.get(f"{api_base}/models", headers=_auth(api_key), timeout=20)
    if r.status_code == 401:
        raise RuntimeError("کلید API نادرست است")
    r.raise_for_status()
    data = r.json()
    return f"اتصال برقرار است ({len(data.get('data', data))} مدل)"


def translate_google(text: str, target: str) -> str:
    """Unofficial free endpoint; the text goes in the POST body, not the URL."""
    r = requests.post("https://translate.googleapis.com/translate_a/single",
                      params={"client": "gtx", "sl": "auto", "tl": target, "dt": "t"},
                      data={"q": text}, timeout=15)
    r.raise_for_status()
    return "".join(part[0] for part in r.json()[0] if part and part[0]).strip()


def speech(cfg, text: str) -> bytes:
    """Text to speech (MP3) with an OpenAI-compatible model; it reads Persian and English."""
    r = requests.post(f"{cfg['api_base']}/audio/speech", headers=_auth(cfg["api_key"]), timeout=60,
                      json={"model": cfg["tts_model"], "input": text, "voice": "alloy", "response_format": "mp3"})
    if not r.ok:
        raise RuntimeError(f"HTTP {r.status_code}: {r.text[:200]}")
    return r.content


def _version(text):
    return tuple(int(n) for n in text.split("."))


def new_release():
    """(version, page address) of a GitHub release newer than this one, else None."""
    r = requests.get(RELEASE_URL, timeout=10)
    if r.status_code == 404:  # nothing released yet
        return None
    r.raise_for_status()
    data = r.json()
    version = data["tag_name"].lstrip("v")
    return (version, data["html_url"]) if _version(version) > _version(APP_VERSION) else None
