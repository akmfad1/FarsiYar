"""Main window: right-hand sidebar with pages. Every change is saved at once."""
import threading

from PySide6.QtCore import QCalendar, QDate, QDateTime, QLocale, QSize, Qt, QTime, QTimer, Signal
from PySide6.QtGui import QPalette
from PySide6.QtWidgets import (QCheckBox, QComboBox, QFrame, QHBoxLayout, QLabel, QLineEdit, QListWidget,
                               QListWidgetItem, QPlainTextEdit, QPushButton, QScrollArea, QSpinBox, QStackedWidget,
                               QToolButton, QVBoxLayout, QWidget)

from ..api import check_connection, new_release
from ..audio import input_devices
from ..config import APP_TITLE, APP_VERSION, DEFAULT_HOTKEYS, FEATURE_HOTKEYS
from ..dictation import COLORS, STATUS_TEXT
from ..hotkeys import display
from ..translator import TARGET_LANGS
from ..winapi import STARTUP_LNK, keyboard_layouts, layout_label, set_autostart
from .widgets import HotkeyEdit, Switch, copy_text, follow_direction, glyph_icon, make_icon

STT_MODELS = ["elevenlabs/scribe-v2", "openai/gpt-4o-transcribe",
              "openai/gpt-4o-mini-transcribe", "openai/whisper-large-v3"]
CHAT_MODELS = ["google/gemini-3.1-flash-lite", "anthropic/claude-haiku-5.5"]
TTS_MODELS = ["openai/gpt-4o-mini-tts", "openai/tts-1"]
SPEECH_LANGS = {"fa": "فارسی", "en": "انگلیسی", "": "تشخیص خودکار"}
DEFAULT_MIC = "پیش‌فرض ویندوز"
ACTION_TITLES = {
    "dictate": "شروع و توقف تایپ صوتی",
    "translate": "ترجمه متن انتخاب‌شده",
    "ocr": "خواندن متن از صفحه (OCR)",
    "translate_window": "باز کردن پنجره ترجمه",
    "translate_replace": "ترجمه و جایگزینی متن انتخاب‌شده",
    "text_menu": "منوی ویرایش متن انتخاب‌شده",
    "convert_word": "تبدیل آخرین کلمه به چیدمان دیگر",
    "convert_line": "تبدیل آخرین خط به چیدمان دیگر",
    "convert_selection": "تبدیل متن انتخاب‌شده به چیدمان دیگر",
    "fix_line": "اصلاح آخرین خط (چیدمان و املا)",
    "dates": "باز کردن صفحه تبدیل تاریخ",
    "toggle_hotkeys": "توقف و ادامه همه میانبرها",
}
FEATURES = {  # switch -> title, description (the order of the list on the home page)
    "dictation_on": ("تایپ صوتی", "صدا به متن فارسی تبدیل و هر جا مکان‌نما باشد نوشته می‌شود."),
    "translate_on": ("ترجمه", "ترجمه متن انتخاب‌شده در پنجره کنار موس، و ترجمه و جایگزینی."),
    "ocr_on": ("خواندن متن از صفحه (OCR)", "دور متن روی صفحه کادر بکشید تا متن و ترجمه‌اش را بگیرید."),
    "text_menu_on": ("منوی ویرایش متن", "درست‌نویسی، بازنویسی، فینگلیش به فارسی و خواندن متن انتخاب‌شده."),
    "selection_bar": ("نوار ابزار انتخاب با موس",
                      "پس از انتخاب متن با موس، دکمه‌های ترجمه، ویرایش و خواندن کنار موس می‌آیند."),
    "layout_on": ("تبدیل چیدمان کیبورد", "آخرین کلمه، آخرین خط یا متن انتخاب‌شده با چیدمان دیگر نوشته "
                                         "می‌شود، و آخرین خط از نظر چیدمان و املا اصلاح می‌شود."),
    "autoswitch": ("تشخیص خودکار چیدمان", "کلمه‌ای که با چیدمان اشتباه تایپ شود، با زدن فاصله درست می‌شود."),
    "snippets_on": ("متن‌های آماده", "کوته‌نوشت و سپس فاصله، جای خود را به متن کامل می‌دهد."),
}
HOTKEY_ERRORS = {"taken": "برنامه دیگری این میانبر را گرفته است.", "invalid": "این میانبر نامعتبر است."}
# Segoe Fluent Icons glyphs
G_HOME, G_MIC, G_GLOBE, G_KEYBOARD, G_SHORTCUT, G_SETTINGS = 0xE80F, 0xE720, 0xE774, 0xE765, 0xE945, 0xE713
G_COPY, G_RESET, G_SNIPPET, G_DELETE, G_CLEAR = 0xE8C8, 0xE777, 0xE70F, 0xE74D, 0xE711
G_CALENDAR = 0xE787

JALALI, GREGORIAN = QCalendar(QCalendar.System.Jalali), QCalendar(QCalendar.System.Gregorian)
FA, EN = QLocale(QLocale.Persian), QLocale(QLocale.English)
FA.setNumberOptions(QLocale.OmitGroupSeparator)
# Qt computes Jalali leap years by a formula; in these years it agrees with the astronomical calendar
JALALI_YEARS = (1277, 1435)
DATE_MODES = (("شمسی به میلادی", JALALI, FA), ("میلادی به شمسی", GREGORIAN, EN))
ZODIAC = ("حمل", "ثور", "جوزا", "سرطان", "اسد", "سنبله", "میزان", "عقرب", "قوس", "جدی", "دلو", "حوت")


def date_distance(date, today, cal):
    """Years, months and days between two dates, counted in the calendar the date was given in."""
    days = date.daysTo(today)
    if not days:
        return "امروز"
    first, last = sorted((date, today))
    a, b = cal.partsFromDate(first), cal.partsFromDate(last)
    months = (b.year - a.year) * 12 + b.month - a.month - (b.day < a.day)
    rest = first.addMonths(months, cal).daysTo(last)
    parts = [(months // 12, "سال"), (months % 12, "ماه"), (rest, "روز")]
    text = " و ".join(f"{FA.toString(n)} {unit}" for n, unit in parts if n)
    total = f" ({FA.toString(abs(days))} روز)" if months else ""
    return f"{text} {'گذشته' if days > 0 else 'مانده'}{total}"


class SettingsWindow(QWidget):
    conn_done = Signal(str)
    update_done = Signal(str)

    def __init__(self, app):
        super().__init__()
        self.app = app
        self.binders = []  # (config key, reload function) to follow changes made elsewhere (tray menu)
        self.setWindowTitle(APP_TITLE)
        self.resize(880, 660)

        lay = QHBoxLayout(self)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(0)
        side = QWidget(objectName="side")
        side.setFixedWidth(210)
        sl = QVBoxLayout(side)
        sl.setContentsMargins(10, 16, 10, 12)
        self.nav = QListWidget(objectName="nav")
        self.nav.setIconSize(QSize(20, 20))
        sl.addWidget(self.nav, 1)
        sl.addWidget(self.hint("تغییرها خودکار ذخیره می‌شوند."))
        self.stack = QStackedWidget()
        lay.addWidget(side)
        lay.addWidget(self.stack, 1)

        self.pages = [(G_HOME, "خانه", self.page_home), (G_MIC, "تایپ صوتی", self.page_dictation),
                      (G_GLOBE, "ترجمه", self.page_translate), (G_KEYBOARD, "چیدمان کیبورد", self.page_keyboard),
                      (G_SNIPPET, "متن‌های آماده", self.page_snippets), (G_CALENDAR, "تبدیل تاریخ", self.page_dates),
                      (G_SHORTCUT, "میانبرها", self.page_hotkeys), (G_SETTINGS, "عمومی", self.page_general)]
        for glyph, title, build in self.pages:
            QListWidgetItem(title, self.nav)
            page = QWidget(objectName="page")
            v = QVBoxLayout(page)
            v.setContentsMargins(28, 22, 28, 22)
            v.setSpacing(14)
            v.addWidget(QLabel(title, objectName="pageTitle"))
            build(v)
            v.addStretch()
            scroll = QScrollArea()
            scroll.setWidget(page)
            scroll.setWidgetResizable(True)
            scroll.setFrameShape(QFrame.NoFrame)
            self.stack.addWidget(scroll)
        self.color_icons()
        self.nav.currentRowChanged.connect(self.stack.setCurrentIndex)
        self.nav.setCurrentRow(0)

        app.cfg_changed.connect(self.on_cfg_changed)
        app.dictation.state_changed.connect(self.refresh_status)
        app.dictation.history_changed.connect(self.refresh_history)
        app.translator.history_changed.connect(self.refresh_translations)
        self.conn_done.connect(self.conn_label.setText)
        self.update_done.connect(self.update_label.setText)

    # ---------- building blocks ----------

    def show_page(self, title):
        self.nav.setCurrentRow([t for _, t, _ in self.pages].index(title))

    def color_icons(self):
        color = self.palette().color(QPalette.WindowText)
        for i, (glyph, _, _) in enumerate(self.pages):
            self.nav.item(i).setIcon(glyph_icon(glyph, color))

    @staticmethod
    def hint(text):
        label = QLabel(text)
        label.setWordWrap(True)
        label.setForegroundRole(QPalette.PlaceholderText)
        return label

    def card(self, v, title=None, extra=None):
        frame = QFrame(objectName="card")
        cv = QVBoxLayout(frame)
        cv.setContentsMargins(18, 14, 18, 16)
        cv.setSpacing(12)
        if title:
            head = QHBoxLayout()
            head.addWidget(QLabel(title, objectName="cardTitle"))
            head.addStretch()
            if extra:
                head.addWidget(extra)
            cv.addLayout(head)
        v.addWidget(frame)
        return cv

    def row(self, cv, label, widget, hint=None):
        h = QHBoxLayout()
        h.setSpacing(16)
        col = QVBoxLayout()
        col.setSpacing(2)
        col.addWidget(QLabel(label))
        if hint:
            col.addWidget(self.hint(hint))
        h.addLayout(col, 1)
        h.addWidget(widget, 0, Qt.AlignVCenter)
        cv.addLayout(h)
        return widget

    def bind(self, key, reload):
        reload()
        self.binders.append((key, reload))

    def switch(self, key):
        sw = Switch()
        sw.toggled.connect(lambda on: self.app.set_cfg(**{key: on}))

        def reload():
            sw.blockSignals(True)
            sw.setChecked(bool(self.app.cfg[key]))
            sw.blockSignals(False)
        self.bind(key, reload)
        return sw

    def combo(self, key, items, editable=False):
        """items: (label, value) pairs; an editable combo stores its text (model names)."""
        cb = QComboBox()
        cb.setMinimumWidth(280)
        cb.setEditable(editable)
        for label, value in items:
            cb.addItem(label, value)

        def reload():
            cb.blockSignals(True)
            i = cb.findData(self.app.cfg[key])
            if i >= 0:
                cb.setCurrentIndex(i)
            elif editable:
                cb.setEditText(str(self.app.cfg[key]))
            cb.blockSignals(False)
        self.bind(key, reload)
        if editable:
            cb.setLayoutDirection(Qt.LeftToRight)
            save = lambda: self.app.set_cfg(**{key: cb.currentText().strip()})
            cb.lineEdit().editingFinished.connect(save)
            cb.activated.connect(lambda _: save())
        else:
            cb.activated.connect(lambda i: self.app.set_cfg(**{key: cb.itemData(i)}))
        return cb

    def spin(self, key, lo, hi, step=1):
        sp = QSpinBox()
        sp.setRange(lo, hi)
        sp.setSingleStep(step)
        sp.setMinimumWidth(110)
        sp.valueChanged.connect(lambda val: self.app.set_cfg(**{key: val}))

        def reload():
            sp.blockSignals(True)
            sp.setValue(self.app.cfg[key])
            sp.blockSignals(False)
        self.bind(key, reload)
        return sp

    def on_cfg_changed(self, keys):
        for key, reload in self.binders:
            if key in keys:
                reload()
        if "theme" in keys:
            self.color_icons()

    # ---------- pages ----------

    def page_home(self, v):
        cv = self.card(v)
        h = QHBoxLayout()
        h.setSpacing(14)
        self.status_icon = QLabel()
        h.addWidget(self.status_icon)
        col = QVBoxLayout()
        col.setSpacing(2)
        col.addWidget(QLabel(APP_TITLE, objectName="appTitle"))
        self.status = QLabel()
        col.addWidget(self.status)
        h.addLayout(col, 1)
        cv.addLayout(h)

        cv = self.card(v, "قابلیت‌ها")
        self.feature_hints = {}
        for key, (title, _) in FEATURES.items():
            self.feature_hints[key] = self.hint("")
            h = QHBoxLayout()
            h.setSpacing(16)
            col = QVBoxLayout()
            col.setSpacing(2)
            col.addWidget(QLabel(title))
            col.addWidget(self.feature_hints[key])
            h.addLayout(col, 1)
            h.addWidget(self.switch(key), 0, Qt.AlignVCenter)
            cv.addLayout(h)
        self.bind("hotkeys", self.refresh_feature_hints)
        self.bind("hotkeys", self.refresh_status)

    def refresh_feature_hints(self):
        for key, (_, text) in FEATURES.items():
            # each combo is one left-to-right unit that never breaks across lines
            combos = ["⁦" + display(self.app.cfg["hotkeys"][n]).replace(" ", " ") + "⁩"
                      for n in FEATURE_HOTKEYS[key] if self.app.cfg["hotkeys"][n]]
            self.feature_hints[key].setText(text + (f"\nمیانبر: {'، '.join(combos)}" if combos else ""))

    def refresh_status(self, *_):
        state = self.app.dictation.state
        self.status_icon.setPixmap(make_icon(state, 52))
        hotkey = display(self.app.cfg["hotkeys"]["dictate"]) or "بدون میانبر"
        paused = "  ·  میانبرها متوقف‌اند" if self.app.paused else ""
        self.status.setText(f'<span style="color:{COLORS[state]}">●</span> {STATUS_TEXT[state]}'
                            f'  ·  تایپ صوتی: {hotkey}{paused}')

    def refresh_history(self):
        self.fill_history(self.history_list, self.app.dictation.history, "هنوز متنی تایپ نشده است.")

    def refresh_translations(self):
        self.fill_history(self.translation_list, self.app.translator.history, "هنوز ترجمه‌ای نشده است.")

    def fill_history(self, layout, items, empty):
        """Rows with the text (a translation shows its source above it), the time and a copy button."""
        while layout.count():
            item = layout.takeAt(0)
            if item.widget():
                item.widget().deleteLater()
        if not items:
            layout.addWidget(self.hint(empty))
        color = self.palette().color(QPalette.WindowText)
        for entry in items:
            value = entry.get("translation", entry["text"])
            row = QFrame(objectName="historyRow")
            h = QHBoxLayout(row)
            h.setContentsMargins(10, 6, 6, 6)
            col = QVBoxLayout()
            col.setSpacing(2)
            if "translation" in entry:
                src = entry["text"]
                col.addWidget(self.hint(src if len(src) <= 120 else src[:117] + "…"))
            text = QLabel(value)
            text.setWordWrap(True)
            text.setTextInteractionFlags(Qt.TextSelectableByMouse)
            col.addWidget(text)
            h.addLayout(col, 1)
            h.addWidget(self.hint(entry["time"].split(" ")[-1]))
            copy = QToolButton()
            copy.setIcon(glyph_icon(G_COPY, color))
            copy.setToolTip("کپی")
            copy.setAutoRaise(True)
            copy.clicked.connect(lambda _=False, t=value: copy_text(t))
            h.addWidget(copy)
            layout.addWidget(row)

    def page_dictation(self, v):
        cv = self.card(v, "ضبط")
        mics = [(DEFAULT_MIC, "")] + [(name, name) for name in input_devices()]
        self.row(cv, "میکروفون", self.combo("microphone", mics))
        self.row(cv, "حداکثر مدت ضبط (ثانیه)", self.spin("max_seconds", 10, 600, 10))
        self.row(cv, "بوق شروع و پایان ضبط", self.switch("beep"))
        self.row(cv, "نشانگر شناور ضبط", self.switch("indicator"),
                 "کادر کوچکی پایین صفحه زمان ضبط و شدت صدا را نشان می‌دهد. Esc ضبط را لغو می‌کند.")
        cv = self.card(v, "تبدیل گفتار به متن")
        self.row(cv, "مدل گفتار به متن", self.combo("model", [(m, m) for m in STT_MODELS], editable=True))
        self.row(cv, "زبان گفتار", self.combo("language", [(n, c) for c, n in SPEECH_LANGS.items()]))
        self.row(cv, "اصلاح کلمه‌های لاتین", self.switch("fix_latin"))
        self.row(cv, "مدل اصلاح", self.combo("fix_model", [(m, m) for m in CHAT_MODELS], editable=True))
        clear = QPushButton("پاک کردن")
        clear.clicked.connect(self.app.dictation.clear_history)
        cv = self.card(v, "۱۰ متن آخر", clear)
        self.history_list = QVBoxLayout()
        self.history_list.setSpacing(8)
        cv.addLayout(self.history_list)
        self.refresh_history()

    def page_translate(self, v):
        models = [(m, m) for m in CHAT_MODELS]
        langs = [(fa, code) for code, (fa, _) in TARGET_LANGS.items()]
        cv = self.card(v, "ترجمه")
        self.row(cv, "موتور ترجمه", self.combo("translate_engine", [("هوش مصنوعی (هرمز)", "llm"),
                                                                    ("Google رایگان", "google")]),
                 "اگر هوش مصنوعی در دسترس نباشد، Google جایگزین می‌شود.")
        self.row(cv, "مدل ترجمه", self.combo("translate_model", models, editable=True))
        self.row(cv, "ترجمه متن فارسی به", self.combo("target_for_persian", langs))
        self.row(cv, "ترجمه متن‌های دیگر به", self.combo("target_for_other", langs))
        self.row(cv, "فرهنگ لغت تک‌کلمه", self.switch("dictionary"),
                 "برای یک یا دو کلمه، چند معنی و یک مثال هم نشان داده می‌شود.")
        cv = self.card(v, "ویرایش و خواندن متن")
        self.row(cv, "مدل خواندن با صدا", self.combo("tts_model", [(m, m) for m in TTS_MODELS], editable=True),
                 "دکمه بلندگو در پنجره ترجمه و «خواندن با صدا» در منوی ویرایش، متن فارسی و انگلیسی را می‌خوانند.")
        cv.addWidget(self.hint("متن را هر جای ویندوز انتخاب کنید و میانبر منوی ویرایش را بزنید: درست‌نویسی (نیم‌فاصله، "
                               "ی و ک فارسی، نشانه‌گذاری)، رسمی‌تر، دوستانه‌تر، کوتاه‌تر، فینگلیش به فارسی، ترجمه و "
                               "جایگزینی، و خواندن با صدا. نتیجه جای متن انتخاب‌شده می‌نشیند. درست‌نویسی و بازنویسی "
                               "با «مدل ترجمه» انجام می‌شوند."))
        cv = self.card(v, "خواندن متن از صفحه (OCR)")
        self.row(cv, "مدل OCR", self.combo("ocr_model", models, editable=True),
                 "با میانبر OCR دور متن روی صفحه کادر بکشید. Esc یا کلیک راست لغو می‌کند.")
        clear = QPushButton("پاک کردن")
        clear.clicked.connect(self.app.translator.clear_history)
        cv = self.card(v, "۱۰ ترجمه آخر", clear)
        self.translation_list = QVBoxLayout()
        self.translation_list.setSpacing(8)
        cv.addLayout(self.translation_list)
        self.refresh_translations()

    def page_keyboard(self, v):
        cv = self.card(v, "چیدمان‌ها")
        items = [(layout_label(h), f"{h:X}") for h in keyboard_layouts()]
        boxes = []

        def save(_=None):
            self.app.set_cfg(layouts=[b.currentData() for b in boxes])

        def reload():
            for b, h in zip(boxes, self.app.layout_pair()):
                b.setCurrentIndex(max(0, b.findData(f"{h:X}")))
        for title in ("چیدمان اول", "چیدمان دوم"):
            cb = QComboBox()
            cb.setMinimumWidth(280)
            for label, value in items:
                cb.addItem(label, value)
            cb.activated.connect(save)
            boxes.append(self.row(cv, title, cb))
        self.bind("layouts", reload)
        self.row(cv, "عوض کردن چیدمان پس از تبدیل", self.switch("switch_layout"))

        cv = self.card(v, "تشخیص خودکار چیدمان")
        self.row(cv, "روشن", self.switch("autoswitch"),
                 "اگر کلمه در زبان چیدمان فعلی نباشد ولی شکل تبدیل‌شده‌اش در زبان دیگر باشد، با زدن فاصله "
                 "تبدیل می‌شود. اگر بلافاصله میانبر تبدیل آخرین کلمه را بزنید، برمی‌گردد و آن کلمه دیگر "
                 "تبدیل نمی‌شود.")
        self.row(cv, "کمترین طول کلمه", self.spin("autoswitch_min", 2, 8))
        clear = QPushButton("پاک کردن")
        clear.clicked.connect(lambda: self.app.set_cfg(autoswitch_ignore=[]))
        ignored = QLabel()
        self.bind("autoswitch_ignore",
                  lambda: ignored.setText(f"کلمه‌هایی که تبدیل نمی‌شوند: {len(self.app.cfg['autoswitch_ignore'])}"))
        h = QHBoxLayout()
        h.addWidget(ignored, 1)
        h.addWidget(clear)
        cv.addLayout(h)

        cv = self.card(v, "اصلاح آخرین خط")
        self.row(cv, "اصلاح املایی و تایپی با هوش مصنوعی", self.switch("spell_ai"),
                 "با میانبر «اصلاح آخرین خط»، هر کلمه با چیدمانی نوشته می‌شود که آن را کلمه درست می‌کند، و "
                 "بعد غلط‌های املایی و تایپی با «مدل اصلاح» صفحه تایپ صوتی درست می‌شوند. بی کلید API یا با "
                 "این گزینه خاموش، فقط چیدمان اصلاح می‌شود. زدن دوباره میانبر، متن اصلی را برمی‌گرداند.")

        cv = self.card(v, "برنامه‌های مستثنا")
        edit = QLineEdit()
        edit.setLayoutDirection(Qt.LeftToRight)
        edit.setPlaceholderText("game.exe, keepass.exe")
        self.bind("excluded_apps", lambda: edit.setText(", ".join(self.app.cfg["excluded_apps"])))
        edit.editingFinished.connect(lambda: self.app.set_cfg(
            excluded_apps=[s.strip().lower() for s in edit.text().split(",") if s.strip()]))
        cv.addWidget(edit)
        cv.addWidget(self.hint("در این برنامه‌ها تبدیل چیدمان کار نمی‌کند. نام فایل exe را با ویرگول جدا کنید."))

    def page_snippets(self, v):
        v.addWidget(self.hint("کوته‌نوشت را هر جای ویندوز تایپ کنید و فاصله بزنید تا متن کامل جایش بنشیند. "
                              "با هر دو چیدمان کیبورد شناخته می‌شود. کلمه‌ای انتخاب کنید که معمولاً تایپ نمی‌کنید، "
                              "مثلاً با یک نشانه در اولش. در برنامه‌های مستثنای صفحه چیدمان کیبورد کار نمی‌کند."))
        cv = self.card(v, "متن‌ها")
        head = QHBoxLayout()
        head.setContentsMargins(10, 0, 40, 0)
        head.setSpacing(10)
        abbr_title = QLabel("کوته‌نوشت")
        abbr_title.setFixedWidth(140)
        head.addWidget(abbr_title)
        head.addWidget(QLabel("متن کامل"), 1)
        cv.addLayout(head)
        self.snippet_rows = QVBoxLayout()
        self.snippet_rows.setSpacing(8)
        cv.addLayout(self.snippet_rows)
        add = QPushButton("+ افزودن متن")
        cv.addWidget(add, 0, Qt.AlignLeading)
        self.snippet_timer = QTimer(self, singleShot=True, interval=600, timeout=self.save_snippets)
        add.clicked.connect(lambda: self.add_snippet_row("", "", focus=True))
        for abbr, text in self.app.cfg["snippets"].items():
            self.add_snippet_row(abbr, text)
        if not self.app.cfg["snippets"]:
            self.add_snippet_row("", "")

    def add_snippet_row(self, abbr, text, focus=False):
        row = QFrame(objectName="historyRow")
        h = QHBoxLayout(row)
        h.setContentsMargins(10, 8, 6, 8)
        h.setSpacing(10)
        key = QLineEdit(abbr)
        key.setPlaceholderText(";sig")
        key.setFixedWidth(140)
        body = QPlainTextEdit(text)
        body.setPlaceholderText("متنی که جای کوته‌نوشت نوشته می‌شود")
        body.setFixedHeight(58)
        delete = QToolButton()
        delete.setIcon(glyph_icon(G_DELETE, self.palette().color(QPalette.WindowText)))
        delete.setToolTip("حذف")
        delete.setAutoRaise(True)
        h.addWidget(key, 0, Qt.AlignVCenter)
        h.addWidget(body, 1)
        h.addWidget(delete, 0, Qt.AlignVCenter)
        row.fields = (key, body)
        for w, get in ((key, key.text), (body, body.toPlainText)):
            follow_direction(w, get())
            w.textChanged.connect(lambda *_, w=w, get=get: (follow_direction(w, get()), self.snippet_timer.start()))

        def remove():
            row.setParent(None)
            row.deleteLater()
            self.save_snippets()
        delete.clicked.connect(remove)
        self.snippet_rows.addWidget(row)
        if focus:
            key.setFocus()

    def save_snippets(self):
        snippets = {}
        for i in range(self.snippet_rows.count()):
            row = self.snippet_rows.itemAt(i).widget()
            if row and row.parent():
                key, body = row.fields
                if key.text().strip() and body.toPlainText():
                    snippets[key.text().strip()] = body.toPlainText()
        self.app.set_cfg(snippets=snippets)

    def page_dates(self, v):
        today = QPushButton("امروز")
        today.clicked.connect(lambda: self.set_date(QDate.currentDate()))
        cv = self.card(v, "تاریخ", today)
        self.date_mode, self.date_day, self.date_month = QComboBox(), QComboBox(), QComboBox()
        self.date_mode.addItems([mode[0] for mode in DATE_MODES])
        self.date_mode.activated.connect(lambda _: self.set_date(self.date))  # same day, other calendar
        self.date_day.addItems([FA.toString(d) for d in range(1, 32)])
        self.date_year = QSpinBox(minimum=1, maximum=9999, buttonSymbols=QSpinBox.NoButtons)  # typed
        self.date_day.currentIndexChanged.connect(self.refresh_date)
        self.date_month.currentIndexChanged.connect(self.refresh_date)
        self.date_year.valueChanged.connect(self.refresh_date)
        h = QHBoxLayout()
        h.setSpacing(12)
        for title, widget, stretch in (("نوع تبدیل", self.date_mode, 3), ("روز", self.date_day, 1),
                                       ("ماه", self.date_month, 3), ("سال", self.date_year, 1)):
            col = QVBoxLayout()
            col.setSpacing(4)
            col.addWidget(self.hint(title))
            col.addWidget(widget)
            h.addLayout(col, stretch)
        cv.addLayout(h)
        self.date_error = QLabel(objectName="error")
        cv.addWidget(self.date_error)

        cv = self.card(v, "نتیجه")
        self.date_result = cv.parentWidget()
        color = self.palette().color(QPalette.WindowText)
        self.date_labels = {}
        for key, title in (("fa", "تاریخ شمسی"), ("en", "تاریخ میلادی")):
            copy = QToolButton()
            copy.setIcon(glyph_icon(G_COPY, color))
            copy.setToolTip("کپی")
            copy.setAutoRaise(True)
            copy.clicked.connect(lambda _=False, k=key: copy_text(self.date_labels[k].text()))
            h = QHBoxLayout()
            h.setSpacing(16)
            h.addWidget(QLabel(title), 1)
            for name in (key + "_long", key):
                self.date_labels[name] = QLabel(textInteractionFlags=Qt.TextSelectableByMouse)
                h.addWidget(self.date_labels[name])
            h.addWidget(copy)
            cv.addLayout(h)
        for key, title in (("distance", "فاصله تا امروز (سن)"), ("zodiac", "برج فلکی"), ("leap", "سال کبیسه")):
            self.date_labels[key] = self.row(cv, title, QLabel())

    def set_date(self, date):
        """Fill the boxes with `date`, in the calendar that is being converted from."""
        _, cal, locale = DATE_MODES[self.date_mode.currentIndex()]
        parts = cal.partsFromDate(date)
        boxes = (self.date_day, self.date_month, self.date_year)
        for box in boxes:
            box.blockSignals(True)
        self.date_month.clear()
        self.date_month.addItems([f"{FA.toString(m)} - {cal.monthName(locale, m)}" for m in range(1, 13)])
        self.date_month.setCurrentIndex(parts.month - 1)
        self.date_year.setValue(parts.year)
        self.date_day.setCurrentIndex(parts.day - 1)
        for box in boxes:
            box.blockSignals(False)
        self.refresh_date()

    def refresh_date(self, *_):
        _, cal, _ = DATE_MODES[self.date_mode.currentIndex()]
        year = self.date_year.value()
        date = cal.dateFromParts(year, self.date_month.currentIndex() + 1, self.date_day.currentIndex() + 1)
        error = ""
        if not date.isValid():
            error = "این ماه چنین روزی ندارد."
        elif not JALALI_YEARS[0] <= JALALI.partsFromDate(date).year <= JALALI_YEARS[1]:
            error = "فقط سال‌های ۱۲۷۷ تا ۱۴۳۵ شمسی (۱۸۹۸ تا ۲۰۵۷ میلادی) تبدیل می‌شوند."
        self.date_error.setText(error)
        self.date_error.setVisible(bool(error))
        self.date_result.setVisible(not error)
        if error:
            return
        self.date = date
        for key, text in {
            "fa_long": JALALI.dateTimeToString("dddd d MMMM yyyy", QDateTime(), date, QTime(), FA),
            "fa": date.toString("yyyy/MM/dd", JALALI),
            "en_long": EN.toString(date, "dddd, MMMM d, yyyy"),
            "en": date.toString("yyyy-MM-dd"),
            "distance": date_distance(date, QDate.currentDate(), cal),
            "zodiac": ZODIAC[JALALI.partsFromDate(date).month - 1],
            "leap": f"سال {FA.toString(year)} کبیسه {'است' if cal.isLeapYear(year) else 'نیست'}",
        }.items():
            self.date_labels[key].setText(text)

    def page_hotkeys(self, v):
        v.addWidget(self.hint("روی هر کادر کلیک کنید و کلیدها را بزنید. دکمه × (یا Backspace در کادر) کار را بدون "
                              "میانبر می‌کند و دکمه کناری پیش‌فرض را برمی‌گرداند. Esc انصراف می‌دهد. لغو ضبط "
                              "همیشه Esc است."))
        cv = self.card(v)
        self.hk_edits, self.hk_errors = {}, {}
        color = self.palette().color(QPalette.WindowText)
        for name, title in ACTION_TITLES.items():
            h = QHBoxLayout()
            col = QVBoxLayout()
            col.setSpacing(2)
            col.addWidget(QLabel(title))
            err = QLabel(objectName="error")
            err.setVisible(False)
            col.addWidget(err)
            h.addLayout(col, 1)
            edit = HotkeyEdit(self.app, self.app.cfg["hotkeys"][name])
            edit.changed.connect(lambda combo, n=name: self.set_hotkey(n, combo))
            h.addWidget(edit)
            reset = QToolButton()
            reset.setIcon(glyph_icon(G_RESET, color))
            reset.setToolTip("پیش‌فرض")
            reset.setAutoRaise(True)
            reset.clicked.connect(lambda _=False, n=name: self.set_hotkey(n, DEFAULT_HOTKEYS[n]))
            h.addWidget(reset)
            clear = QToolButton()
            clear.setIcon(glyph_icon(G_CLEAR, color))
            clear.setToolTip("بدون میانبر")
            clear.setAutoRaise(True)
            clear.clicked.connect(lambda _=False, n=name: self.set_hotkey(n, ""))
            h.addWidget(clear)
            cv.addLayout(h)
            self.hk_edits[name], self.hk_errors[name] = edit, err
        self.bind("hotkeys", self.refresh_hotkeys)

    def set_hotkey(self, name, combo):
        hotkeys = dict(self.app.cfg["hotkeys"])
        other = next((n for n, c in hotkeys.items() if combo and c == combo and n != name), None)
        if other:
            self.hk_edits[name].set_combo(hotkeys[name])
            self.hk_errors[name].setText(f"این میانبر برای «{ACTION_TITLES[other]}» است.")
            self.hk_errors[name].setVisible(True)
            return
        hotkeys[name] = combo
        self.app.set_cfg(hotkeys=hotkeys)

    def refresh_hotkeys(self):
        for name, edit in self.hk_edits.items():
            edit.set_combo(self.app.cfg["hotkeys"][name])
            err = HOTKEY_ERRORS.get(self.app.hotkey_errors.get(name), "")
            self.hk_errors[name].setText(err)
            self.hk_errors[name].setVisible(bool(err))

    def page_general(self, v):
        cv = self.card(v, "اتصال API")
        base = QLineEdit()
        base.setLayoutDirection(Qt.LeftToRight)
        base.setMinimumWidth(320)
        self.bind("api_base", lambda: base.setText(self.app.cfg["api_base"]))

        def save_base():
            url = base.text().strip().rstrip("/")
            if url.startswith(("http://", "https://")):
                self.app.set_cfg(api_base=url)
            else:
                self.conn_label.setText("آدرس API باید با https:// شروع شود")
        base.editingFinished.connect(save_base)
        self.row(cv, "آدرس API", base)

        key = QLineEdit()
        key.setLayoutDirection(Qt.LeftToRight)
        key.setEchoMode(QLineEdit.Password)
        key.setMinimumWidth(320)
        self.bind("api_key", lambda: key.setText(self.app.cfg["api_key"]))
        key.editingFinished.connect(lambda: self.app.set_cfg(api_key=key.text().strip()))
        show = QCheckBox("نمایش")
        show.toggled.connect(lambda on: key.setEchoMode(QLineEdit.Normal if on else QLineEdit.Password))
        box = QWidget()
        bl = QHBoxLayout(box)
        bl.setContentsMargins(0, 0, 0, 0)
        bl.addWidget(key)
        bl.addWidget(show)
        self.row(cv, "کلید API", box)

        test = QPushButton("آزمایش اتصال")
        self.conn_label = QLabel()

        def run_test():
            self.conn_label.setText("در حال بررسی…")
            url, k = base.text().strip().rstrip("/"), key.text().strip()

            def work():
                try:
                    msg = "✓ " + check_connection(url, k)
                except Exception as e:
                    msg = f"✗ {e}"[:90]
                self.conn_done.emit(msg)
            threading.Thread(target=work, daemon=True).start()
        test.clicked.connect(run_test)
        h = QHBoxLayout()
        h.addWidget(self.conn_label, 1)
        h.addWidget(test)
        cv.addLayout(h)

        cv = self.card(v, "برنامه")
        auto = Switch(STARTUP_LNK.exists())
        auto_err = self.hint("")

        def toggle_autostart(on):
            try:
                set_autostart(on)
                auto_err.setText("")
            except Exception as e:
                auto_err.setText(f"انجام نشد: {e}"[:90])
                auto.setChecked(STARTUP_LNK.exists())
        auto.toggled.connect(toggle_autostart)
        self.row(cv, "اجرا با روشن شدن ویندوز", auto)
        cv.addWidget(auto_err)
        self.row(cv, "تم", self.combo("theme", [("هماهنگ با ویندوز", "auto"), ("روشن", "light"), ("تیره", "dark")]))

        check = QPushButton("بررسی نسخه تازه")
        self.update_label = self.hint("")
        self.update_label.setOpenExternalLinks(True)

        def run_check():
            self.update_label.setText("در حال بررسی…")

            def work():
                try:
                    release = new_release()
                    msg = (f'نسخه {release[0]} منتشر شده است: <a href="{release[1]}">دریافت</a>' if release
                           else "✓ تازه‌ترین نسخه را دارید.")
                except Exception as e:
                    msg = f"✗ بررسی انجام نشد: {type(e).__name__}"
                self.update_done.emit(msg)
            threading.Thread(target=work, daemon=True).start()
        check.clicked.connect(run_check)
        self.row(cv, f"نسخه {APP_VERSION}", check)
        cv.addWidget(self.update_label)

    def showEvent(self, e):
        if not e.spontaneous():  # opened, not restored from the taskbar
            self.set_date(QDate.currentDate())
        super().showEvent(e)

    def closeEvent(self, e):
        e.ignore()
        self.hide()
