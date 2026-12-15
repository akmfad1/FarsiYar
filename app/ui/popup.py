"""Translation popup and the screen-region picker for OCR."""
from html import escape

from PySide6.QtCore import QEvent, QPointF, QRect, QRectF, Qt
from PySide6.QtGui import QColor, QCursor, QKeySequence, QPainter, QPalette, QPen, QShortcut
from PySide6.QtWidgets import (QComboBox, QFrame, QGraphicsDropShadowEffect, QHBoxLayout, QLabel,
                               QPlainTextEdit, QPushButton, QScrollArea, QToolButton, QVBoxLayout, QWidget)

from ..translator import TARGET_LANGS, is_rtl
from ..winapi import set_foreground
from .widgets import copy_text, cursor_screen_geo, follow_direction, glyph_icon

WIDTH = 480
ENGINES = {"llm": "هوش مصنوعی", "google": "Google"}
G_SPEAK = 0xE767


def _dir(text):
    return Qt.RightToLeft if is_rtl(text) else Qt.LeftToRight


def _p(text, bold=""):
    d = "rtl" if is_rtl(text) else "ltr"
    return f'<p dir="{d}" style="margin:0 0 4px 0">{bold}{escape(text)}</p>'


class TranslationPopup(QWidget):
    def __init__(self, translator):
        super().__init__(None, Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint)
        self.t = translator
        self.hwnd = None
        self.was_active = False
        self.setAttribute(Qt.WA_TranslucentBackground)
        self.setFixedWidth(WIDTH)

        outer = QVBoxLayout(self)
        outer.setContentsMargins(16, 12, 16, 20)  # room for the shadow
        frame = QFrame(objectName="popup")
        frame.setGraphicsEffect(QGraphicsDropShadowEffect(blurRadius=30, offset=QPointF(0, 5),
                                                          color=QColor(0, 0, 0, 100)))
        outer.addWidget(frame)
        v = QVBoxLayout(frame)
        v.setContentsMargins(16, 10, 16, 14)
        v.setSpacing(8)
        color = self.palette().color(QPalette.WindowText)

        head = QHBoxLayout()
        head.addWidget(QLabel("ترجمه به"))
        self.target = QComboBox()
        for code, (fa, _) in TARGET_LANGS.items():
            self.target.addItem(fa, code)
        self.target.activated.connect(lambda _: self.retranslate())
        head.addWidget(self.target)
        head.addStretch()
        self.engine = QLabel()
        self.engine.setForegroundRole(QPalette.PlaceholderText)
        head.addWidget(self.engine)
        close = QToolButton()
        close.setIcon(glyph_icon(0xE711, color))
        close.setAutoRaise(True)
        close.clicked.connect(self.hide)
        head.addWidget(close)
        v.addLayout(head)

        self.src_toggle = QToolButton(text="متن اصلی", checkable=True)
        self.src_toggle.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        self.src_toggle.setAutoRaise(True)
        self.src_toggle.toggled.connect(self._show_source)
        src_row = QHBoxLayout()
        src_row.addWidget(self.src_toggle)
        src_row.addWidget(self._speak_button("خواندن متن اصلی با صدا", lambda: self.source.toPlainText(), color))
        src_row.addStretch()
        v.addLayout(src_row)
        self.source = QPlainTextEdit()
        self.source.setPlaceholderText("متن را بنویسید و Ctrl+Enter بزنید")
        self.source.setFixedHeight(100)
        self.source.textChanged.connect(lambda: follow_direction(self.source, self.source.toPlainText()))
        QShortcut(QKeySequence("Ctrl+Return"), self.source, self.retranslate)
        QShortcut(QKeySequence("Ctrl+Enter"), self.source, self.retranslate)
        v.addWidget(self.source)

        self.result = QLabel(objectName="result")
        self.result.setWordWrap(True)
        self.result.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.result.setAlignment(Qt.AlignLeft | Qt.AlignTop)
        self.scroll = QScrollArea(objectName="resultScroll")
        self.scroll.setWidget(self.result)
        self.scroll.setWidgetResizable(True)
        self.scroll.setFrameShape(QFrame.NoFrame)
        v.addWidget(self.scroll)
        self.dictionary = QLabel(objectName="dictionary")
        self.dictionary.setWordWrap(True)
        self.dictionary.setTextInteractionFlags(Qt.TextSelectableByMouse)
        v.addWidget(self.dictionary)

        foot = QHBoxLayout()
        self.copy_btn = QPushButton("کپی ترجمه")
        self.copy_btn.clicked.connect(lambda: self._copy(self.result.text()))
        self.copy_src_btn = QPushButton("کپی متن اصلی")
        self.copy_src_btn.clicked.connect(lambda: self._copy(self.source.toPlainText()))
        self.replace_btn = QPushButton("جایگزینی در متن")
        self.replace_btn.clicked.connect(self._replace)
        for b in (self.copy_btn, self.copy_src_btn, self.replace_btn):
            foot.addWidget(b)
        foot.addStretch()
        foot.addWidget(self._speak_button("خواندن ترجمه با صدا", self.result.text, color))
        v.addLayout(foot)
        QShortcut(QKeySequence("Esc"), self, self.hide)

    def _speak_button(self, tip, get_text, color):
        b = QToolButton()
        b.setIcon(glyph_icon(G_SPEAK, color))
        b.setToolTip(tip)
        b.setAutoRaise(True)
        b.clicked.connect(lambda: self.t.speak(get_text()))
        return b

    def open(self, text, hwnd, ocr=False):
        """Show near the mouse (or in the middle of the screen for a typed text)."""
        self.hwnd = hwnd
        self.was_active = False
        self.source.setPlainText(text)
        self.replace_btn.setVisible(bool(hwnd))
        self.copy_src_btn.setVisible(ocr)
        manual = not text and not ocr
        self.src_toggle.setChecked(not text)  # typed text or OCR: show the source box
        self._show_source(not text)
        self.dictionary.hide()
        self.engine.setText("")
        self._set_result("در حال خواندن…" if ocr else ("" if manual else "در حال ترجمه…"))
        self.copy_btn.setEnabled(False)
        self._place(manual)
        self.show()
        self.raise_()
        self.activateWindow()
        set_foreground(int(self.winId()))
        if manual:
            self.target.setCurrentIndex(self.target.findData(self.t.app.cfg["target_for_other"]))
            self.source.setFocus()

    def show_result(self, res):
        if "source" in res:
            self.source.setPlainText(res["source"])
        self.target.setCurrentIndex(max(0, self.target.findData(res["target"])))
        self.engine.setText(ENGINES.get(res["engine"], ""))
        self._set_result(res["translation"] or "ترجمه‌ای برنگشت.")
        self.copy_btn.setEnabled(bool(res["translation"]))
        d = res.get("dictionary")
        if d and (d.get("meanings") or d.get("example")):
            parts = []
            for m in d.get("meanings", [])[:3]:
                items = m.get("items", [])
                sep = "، " if is_rtl("".join(items)) else ", "
                parts.append(_p(sep.join(items), f"<b>{escape(m.get('pos', ''))}</b>: "))
            ex = d.get("example") or {}
            if ex.get("source"):
                parts.append("<hr>" + _p(ex["source"]) + _p(ex.get("target", "")))
            self.dictionary.setText("".join(parts))
            self.dictionary.show()
        else:
            self.dictionary.hide()
        self._fit()

    def show_error(self, msg):
        self._set_result(f"ترجمه انجام نشد: {msg}")
        self._fit()

    def retranslate(self):
        text = self.source.toPlainText().strip()
        if text:
            self._set_result("در حال ترجمه…")
            self.dictionary.hide()
            self.t.request(text, self.target.currentData())
            self._fit()

    def _show_source(self, on):
        self.source.setVisible(on)
        self.src_toggle.setArrowType(Qt.DownArrow if on else Qt.RightArrow)
        self._fit()

    def _set_result(self, text):
        self.result.setText(text)
        self.result.setLayoutDirection(_dir(text))

    def _fit(self):
        """Grow with the text up to a limit, then scroll; keep the popup on screen."""
        width = WIDTH - 32 - 32 - 12
        self.scroll.setFixedHeight(min(max(self.result.heightForWidth(width), 24) + 6, 320))
        self.adjustSize()
        self._clamp(self.pos().x(), self.pos().y(), self.screen().availableGeometry())

    def _place(self, center):
        self.adjustSize()
        pos, geo = QCursor.pos(), cursor_screen_geo()
        if center:
            self._clamp(geo.center().x() - self.width() // 2, geo.top() + geo.height() // 4, geo)
        else:
            self._clamp(pos.x() - self.width() + 60, pos.y() + 14, geo)

    def _clamp(self, x, y, geo):
        x = max(geo.left(), min(x, geo.right() - self.width()))
        if y + self.height() > geo.bottom():
            y = max(geo.top(), geo.bottom() - self.height())
        self.move(x, max(geo.top(), y))

    def _copy(self, text):
        copy_text(text)
        self.hide()

    def _replace(self):
        self.hide()
        self.t.replace(self.hwnd, self.result.text())

    def mousePressEvent(self, e):
        # drag by any empty part; buttons and selectable text keep their own clicks
        if e.button() == Qt.LeftButton:
            self.windowHandle().startSystemMove()

    def event(self, e):
        # close when the user clicks somewhere else
        if e.type() == QEvent.WindowActivate:
            self.was_active = True
        elif e.type() == QEvent.WindowDeactivate and self.was_active:
            self.hide()
        return super().event(e)


class OcrOverlay(QWidget):
    """Frozen, dimmed screenshot of one screen; drag a box around the text."""

    def __init__(self, screen, on_done):
        super().__init__(None, Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint)
        self.on_done = on_done
        self.shot = screen.grabWindow(0)
        self.origin = None
        self.sel = QRect()
        self.setGeometry(screen.geometry())
        self.setCursor(Qt.CrossCursor)
        self.show()
        self.raise_()
        self.activateWindow()
        set_foreground(int(self.winId()))

    def _source_rect(self, r):
        k = self.shot.width() / max(1, self.width())
        return QRect(round(r.x() * k), round(r.y() * k), round(r.width() * k), round(r.height() * k))

    def paintEvent(self, _):
        p = QPainter(self)
        p.drawPixmap(self.rect(), self.shot)
        p.fillRect(self.rect(), QColor(0, 0, 0, 120))
        if not self.sel.isEmpty():
            p.drawPixmap(self.sel, self.shot, self._source_rect(self.sel))
            p.setPen(QPen(QColor("#2E9E8F"), 2))
            p.drawRect(self.sel)
        hint = "برای خواندن متن، دور آن کادر بکشید  ·  Esc برای لغو"
        box = QRectF(self.width() / 2 - 230, 28, 460, 40)
        p.setRenderHint(QPainter.Antialiasing)
        p.setPen(Qt.NoPen)
        p.setBrush(QColor(28, 28, 32, 230))
        p.drawRoundedRect(box, 20, 20)
        p.setPen(QColor("white"))
        p.drawText(box, Qt.AlignCenter, hint)

    def mousePressEvent(self, e):
        if e.button() == Qt.RightButton:
            self.on_done(None)
        elif e.button() == Qt.LeftButton:
            self.origin = e.position().toPoint()
            self.sel = QRect()

    def mouseMoveEvent(self, e):
        if self.origin is not None:
            self.sel = QRect(self.origin, e.position().toPoint()).normalized()
            self.update()

    def mouseReleaseEvent(self, e):
        if e.button() != Qt.LeftButton or self.origin is None:
            return
        self.origin = None
        if self.sel.width() > 4 and self.sel.height() > 4:
            self.on_done(self.shot.copy(self._source_rect(self.sel)).toImage())

    def keyPressEvent(self, e):
        if e.key() == Qt.Key_Escape:
            self.on_done(None)
