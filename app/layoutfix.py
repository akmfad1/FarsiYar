"""Retype text typed with the wrong keyboard layout (like Mahou), by hand or automatically."""
import re
import threading

from .config import DATA_DIR
from .hotkeys import MOUSE_DOWNS, held_mods
from .winapi import (CHAR_VKS, MODIFIER_VKS, VK_BACK, VK_SHIFT, combo_held, convert_text, copy_selection,
                     foreground, held, layout_lang, layout_table, paste_text, process_name, send_backspaces,
                     send_text, source_layout, switch_layout, thread_layout, wait_modifiers_released)

SPACE = 0x20
CHAR_KEYS = set(CHAR_VKS)
MODIFIERS = MODIFIER_VKS | {0x14}  # + Caps Lock
# keys that move the caret: whatever was typed before is no longer "the last word"
RESET_KEYS = {0x0D, 0x09, 0x1B, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E}
MAX_KEYS = 300
ARABIC_FORMS = str.maketrans("يك", "یک")
EDGES = re.compile(r"^\W+|\W+$")


def normalize(word):
    return EDGES.sub("", word.lower().translate(ARABIC_FORMS))


def load_words(lang):
    path = DATA_DIR / f"words_{lang}.txt"
    return set(path.read_text(encoding="utf-8").translate(ARABIC_FORMS).split()) if path.exists() else set()


class LayoutFixer:
    """The hook thread only records keys; conversions run on worker threads (they block)."""

    def __init__(self, app):
        self.app = app
        self.keys = []  # [vk, shift, layout] per typed character since the last caret move
        self.fg = None
        self.excluded = False
        self.lock = threading.Lock()
        self.auto_forms = None  # both forms of the last automatic conversion, for undo
        self.words = None  # loaded in the background; automatic detection waits for it

    @property
    def cfg(self):
        return self.app.cfg

    def start(self):
        def warm_up():  # keep slow first-time work out of the keyboard hook
            for hkl in self.app.layout_pair():
                layout_table(hkl)
            self.words = {"en": load_words("en"), "fa": load_words("fa")}
        threading.Thread(target=warm_up, daemon=True).start()

    @staticmethod
    def render(keys, layout=None):
        return "".join(layout_table(layout or k[2]).get((k[0], k[1], False), "") for k in keys)

    def _reset(self):
        self.keys.clear()
        self.auto_forms = None

    # ---------- hook thread ----------

    def on_mouse(self, msg, x, y):
        if msg in MOUSE_DOWNS:  # the caret moves: the last word is gone
            with self.lock:
                self._reset()

    def on_key(self, vk, down):
        if not down or vk in MODIFIERS:
            return
        if (held_mods(), vk) in self.app.hotkeys.combos:
            return  # our own hotkey (e.g. Insert, Ctrl+Alt+Q): it must not clear the word it converts
        with self.lock:
            hwnd, tid, pid = foreground()
            if hwnd != self.fg:
                self.fg = hwnd
                self.keys.clear()
                self.excluded = bool(self.cfg["excluded_apps"]) and process_name(pid) in self.cfg["excluded_apps"]
            if self.excluded:
                return
            if vk in RESET_KEYS or combo_held():
                self._reset()
                return
            if vk == VK_BACK:
                if self.keys:
                    self.keys.pop()
                self.auto_forms = None
                return
            if vk not in CHAR_KEYS:
                return  # Pause, F keys…: leave the buffer as it is
            hkl = thread_layout(tid)
            shift = bool(held(VK_SHIFT))
            if (vk, shift, False) not in layout_table(hkl):
                self._reset()
                return
            self.keys.append([vk, shift, hkl])
            del self.keys[:-MAX_KEYS]
            self.auto_forms = None
            if vk == SPACE and not self._check_snippet() and self.cfg["autoswitch"] and self.words:
                self._check_auto()

    def _check_snippet(self):
        """On a space: replace a typed abbreviation and the space with its text."""
        if not self.cfg["snippets_on"] or not self.cfg["snippets"]:
            return False
        word, tail = self._last_word(self.keys[:-1])
        if tail or not word:
            return False
        typed = self.render(word)
        # also match the abbreviation typed with the other layout (";sig" typed as "کسهل")
        forms = [typed] + [self.render(word, hkl) for hkl in self.app.layout_pair()]
        abbr = next((f for f in forms if f in self.cfg["snippets"]), None)
        if abbr is None:
            return False
        self._reset()
        threading.Timer(0.03, self.expand, (len(typed) + 1, self.cfg["snippets"][abbr])).start()
        return True

    def expand(self, n, text):
        send_backspaces(n)
        paste_text(text, keep_clipboard=True)

    def _check_auto(self):
        """On a space: convert the word before it if only the other layout makes it a real word."""
        word = self._last_word(self.keys[:-1])[0]
        if len(word) < self.cfg["autoswitch_min"] or len({k[2] for k in word}) != 1:
            return
        a, b = self.app.layout_pair()
        hkl = word[0][2]
        other = b if hkl == a else a
        langs = layout_lang(hkl), layout_lang(other)
        if hkl == other or not all(langs):
            return
        cur, alt = normalize(self.render(word)), normalize(self.render(word, other))
        ignore = self.cfg["autoswitch_ignore"]
        if not cur or cur in ignore or alt in ignore:
            return
        if cur not in self.words[langs[0]] and alt in self.words[langs[1]]:
            # run after the space has reached the app
            threading.Timer(0.03, self.convert, kwargs={"auto": True, "expect": len(self.keys)}).start()

    @staticmethod
    def _last_word(keys):
        """(word keys, trailing space keys) at the end of the buffer."""
        i = len(keys)
        while i and keys[i - 1][0] == SPACE:
            i -= 1
        j = i
        while j and keys[j - 1][0] != SPACE:
            j -= 1
        return keys[j:i], keys[i:]

    # ---------- conversions (worker threads) ----------

    def convert(self, whole_line=False, auto=False, expect=None):
        """Retype the last word (or line) with the other layout; again to undo."""
        if not auto:
            wait_modifiers_released()
        a, b = self.app.layout_pair()
        with self.lock:
            if expect is not None and len(self.keys) != expect:
                return  # typing went on before the automatic conversion could run
            word, tail = self._last_word(self.keys)
            segment = self.keys[:len(self.keys) - len(tail)] if whole_line else word
            if not segment:
                return
            before = self.render(segment + tail)
            undo = None if auto else self.auto_forms
            for k in segment:
                k[2] = b if k[2] == a else a
            after = self.render(segment) + self.render(tail)
            target = segment[-1][2]
            self.auto_forms = ((normalize(self.render(segment, b if target == a else a)),
                                normalize(self.render(segment))) if auto else None)
        send_backspaces(len(before))
        send_text(after)
        if self.cfg["switch_layout"]:
            switch_layout(target)
        if undo:  # the user undid an automatic conversion: never convert this word again
            self.app.set_cfg(autoswitch_ignore=self.cfg["autoswitch_ignore"] + list(undo))

    def convert_selection(self):
        text = copy_selection()
        if not text:
            return
        a, b = self.app.layout_pair()
        src = source_layout(text, a, b)
        dst = b if src == a else a
        paste_text(convert_text(text, src, dst))
        if self.cfg["switch_layout"]:
            switch_layout(dst)
