"""Small reusable widgets: tray icon image, glyph icons, switch, hotkey box, recording indicator."""
import time

from PySide6.QtCore import QPointF, QRectF, Qt, QTimer, Signal
from PySide6.QtGui import QColor, QCursor, QFont, QGuiApplication, QIcon, QLinearGradient, QPainter, QPainterPath, QPalette, QPixmap
from PySide6.QtWidgets import QAbstractButton, QLineEdit, QPlainTextEdit, QToolTip, QWidget

from ..hotkeys import MODS, VK_NAMES, combo_name, display
from ..winapi import MODIFIER_VKS

ICON_FONT = "Segoe Fluent Icons"
FA_DIGITS = str.maketrans("0123456789", "۰۱۲۳۴۵۶۷۸۹")


def cursor_screen_geo():
    """Usable area of the screen the mouse is on."""
    screen = QGuiApplication.screenAt(QCursor.pos()) or QGuiApplication.primaryScreen()
    return screen.availableGeometry()


def follow_direction(widget, text):
    """Right-to-left for Persian (or empty) text, left-to-right otherwise, so ';sig' does not show as 'sig;'.

    A QPlainTextEdit keeps aligning its paragraphs to the left in a right-to-left widget, so its text
    option is set too.
    """
    from ..translator import is_rtl
    rtl = is_rtl(text) or not text.strip()
    direction = Qt.RightToLeft if rtl else Qt.LeftToRight
    widget.setLayoutDirection(direction)
    if isinstance(widget, QPlainTextEdit):
        opt = widget.document().defaultTextOption()
        if opt.textDirection() != direction:
            opt.setTextDirection(direction)
            opt.setAlignment((Qt.AlignRight if rtl else Qt.AlignLeft) | Qt.AlignAbsolute)
            widget.document().setDefaultTextOption(opt)


def copy_text(text):
    QGuiApplication.clipboard().setText(text)
    QToolTip.showText(QCursor.pos(), "کپی شد")


ICON_GRADIENTS = {"idle": ("#14B8A6", "#2563EB"), "recording": ("#F87171", "#DC2626"),
                  "busy": ("#FBBF24", "#EA580C"), "error": ("#A1A1AA", "#52525B")}


def _bubble(x, y, w, h, s, tail_left):
    path = QPainterPath()
    path.addRoundedRect(QRectF(x * s, y * s, w * s, h * s), 8 * s, 8 * s)
    tx = x + 4 if tail_left else x + w - 4
    tail = QPainterPath(QPointF((tx + (2 if tail_left else -2)) * s, (y + h - 4) * s))
    tail.lineTo((tx - (1 if tail_left else -1)) * s, (y + h + 8) * s)
    tail.lineTo((tx + (12 if tail_left else -12)) * s, (y + h - 1) * s)
    tail.closeSubpath()
    return path.united(tail)


def _text(p, rect, text, px, color, family, weight):
    font = QFont(family)
    font.setWeight(weight)
    font.setPixelSize(max(1, int(px)))
    p.setFont(font)
    p.setPen(QColor(color))
    p.drawText(rect, Qt.AlignCenter, text)


def make_icon(state="idle", size=64) -> QPixmap:
    """«A» and «ف» speech bubbles (speech, translation, Persian) on a gradient tile whose colors show
    the app state; small sizes show only «ف» so it stays readable in the tray."""
    c1, c2 = ICON_GRADIENTS[state]
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHints(QPainter.Antialiasing | QPainter.TextAntialiasing)
    s = size / 64
    grad = QLinearGradient(0, 0, size, size)
    grad.setColorAt(0, QColor(c1))
    grad.setColorAt(1, QColor(c2))
    p.setPen(Qt.NoPen)
    p.setBrush(grad)
    p.drawRoundedRect(QRectF(1 * s, 1 * s, 62 * s, 62 * s), 15 * s, 15 * s)
    fa = QGuiApplication.font().family()
    if size >= 32:
        p.setBrush(QColor(255, 255, 255, 120))
        p.drawPath(_bubble(8, 8, 28, 22, s, True))
        _text(p, QRectF(8 * s, 7 * s, 28 * s, 22 * s), "A", 17 * s, c2, "Segoe UI", QFont.Bold)
        p.setPen(Qt.NoPen)
        p.setBrush(Qt.white)
        p.drawPath(_bubble(24, 25, 32, 27, s, False))
        _text(p, QRectF(24 * s, 25 * s, 32 * s, 27 * s), "ف", 23 * s, c2, fa, QFont.Black)
    else:  # tray size: one white «ف» bubble, the front bubble of the large icon
        p.setBrush(Qt.white)
        p.drawPath(_bubble(7, 8, 50, 38, s, False))
        _text(p, QRectF(7 * s, 4 * s, 50 * s, 42 * s), "ف", 40 * s, c2, fa, QFont.Black)
    p.end()
    return pm


def app_icon(state="idle") -> QIcon:
    icon = QIcon()
    for size in (16, 20, 24, 32, 40, 48, 64, 256):
        icon.addPixmap(make_icon(state, size))
    return icon


def glyph_icon(code: int, color: QColor, size=32) -> QIcon:
    """Icon from a Segoe Fluent Icons glyph."""
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.TextAntialiasing)
    font = QFont(ICON_FONT)
    font.setPixelSize(int(size * 0.7))
    p.setFont(font)
    p.setPen(color)
    p.drawText(pm.rect(), Qt.AlignCenter, chr(code))
    p.end()
    return QIcon(pm)


class Switch(QAbstractButton):
    """Toggle switch; mirrored in right-to-left layouts (on = knob on the left)."""

    def __init__(self, checked=False, parent=None):
        super().__init__(parent)
        self.setCheckable(True)
        self.setChecked(checked)
        self.setCursor(Qt.PointingHandCursor)
        self.setFixedSize(44, 24)

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        pal = self.palette()
        on = self.isChecked()
        track = QColor(pal.color(QPalette.Accent if on else QPalette.Mid))
        if not self.isEnabled():
            track.setAlpha(80)
        p.setPen(Qt.NoPen)
        p.setBrush(track)
        p.drawRoundedRect(QRectF(1, 1, self.width() - 2, self.height() - 2), 11, 11)
        knob_right = on != self.isRightToLeft()
        cx = self.width() - 12 if knob_right else 12
        p.setBrush(QColor("white"))
        p.drawEllipse(QPointF(cx, self.height() / 2), 8, 8)


class HotkeyEdit(QLineEdit):
    """Click, then press the keys. Backspace or Delete clears; Esc cancels.

    Records virtual-key codes, so a Persian keyboard layout makes no difference.
    """
    changed = Signal(str)

    def __init__(self, app, combo):
        super().__init__()
        self.app = app
        self.combo = combo
        self.setReadOnly(True)
        self.setAlignment(Qt.AlignCenter)
        self.setLayoutDirection(Qt.LeftToRight)
        self.setPlaceholderText("بدون میانبر")
        self.setMinimumWidth(190)
        self.setText(display(combo))

    def set_combo(self, combo):
        self.combo = combo
        if not self.hasFocus():
            self.setText(display(combo))

    def focusInEvent(self, e):
        super().focusInEvent(e)
        self.app.suspend_hotkeys(True)  # otherwise the current hotkey would fire instead
        self.setText("کلیدها را بزنید…")

    def focusOutEvent(self, e):
        super().focusOutEvent(e)
        self.setText(display(self.combo))
        self.app.suspend_hotkeys(False)

    def keyPressEvent(self, e):
        vk = e.nativeVirtualKey()
        m = e.modifiers()
        mods = ((MODS["ctrl"] if m & Qt.ControlModifier else 0) | (MODS["alt"] if m & Qt.AltModifier else 0)
                | (MODS["shift"] if m & Qt.ShiftModifier else 0) | (MODS["win"] if m & Qt.MetaModifier else 0))
        if vk in MODIFIER_VKS:
            self.setText(display(combo_name(mods, 0).rsplit("+", 1)[0]) + " + …" if mods else "")
            return
        if not mods and vk == 0x1B:  # Esc
            self.clearFocus()
            return
        if not mods and vk in (0x08, 0x2E):  # Backspace / Delete
            combo = ""
        elif vk in VK_NAMES:
            combo = combo_name(mods, vk)
        else:
            return
        self.combo = combo
        self.clearFocus()
        self.changed.emit(combo)


class RecordingIndicator(QWidget):
    """Floating pill at the bottom of the screen while recording or transcribing."""

    def __init__(self, dictation):
        super().__init__(None, Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint
                         | Qt.WindowDoesNotAcceptFocus | Qt.WindowTransparentForInput)
        self.dictation = dictation
        self.setAttribute(Qt.WA_TranslucentBackground)
        self.setAttribute(Qt.WA_ShowWithoutActivating)
        self.setFixedSize(270, 46)
        self.timer = QTimer(self, interval=60, timeout=self.update)

    def show_state(self, state, enabled=True):
        if enabled and state in ("recording", "busy"):
            geo = cursor_screen_geo()
            self.move(geo.center().x() - self.width() // 2, geo.bottom() - self.height() - 48)
            self.show()
            self.timer.start()
        else:
            self.hide()
            self.timer.stop()

    def paintEvent(self, _):
        p = QPainter(self)
        p.setRenderHint(QPainter.Antialiasing)
        w, h = self.width(), self.height()
        p.setPen(Qt.NoPen)
        p.setBrush(QColor(28, 28, 32, 235))
        p.drawRoundedRect(QRectF(0, 0, w, h), h / 2, h / 2)
        recording = self.dictation.state == "recording"
        dot = QColor("#E5484D" if recording else "#F5A524")
        dot.setAlphaF(0.55 + 0.45 * abs((time.time() * 1.6) % 2 - 1))
        p.setBrush(dot)
        p.drawEllipse(QPointF(w - 24, h / 2), 7, 7)
        p.setPen(QColor("white"))
        text_rect = QRectF(70, 0, w - 112, h)
        if recording:
            secs = int(time.time() - self.dictation.started)
            label = f"{secs // 60}:{secs % 60:02d}".translate(FA_DIGITS) + "   ·   Esc برای لغو"
            # level meter on the left
            level = self.dictation.rec.level
            p.setPen(Qt.NoPen)
            p.setBrush(QColor(255, 255, 255, 200))
            for i, k in enumerate((0.5, 0.8, 1.0, 0.8, 0.5)):
                bar = max(4.0, (h - 22) * min(1.0, level * 2.2) * k)
                p.drawRoundedRect(QRectF(18 + i * 8, (h - bar) / 2, 4, bar), 2, 2)
            p.setPen(QColor("white"))
        else:
            label = "در حال تبدیل…"
        p.drawText(text_rect, Qt.AlignVCenter | Qt.AlignRight | Qt.AlignAbsolute, label)
