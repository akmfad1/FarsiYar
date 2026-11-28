"""Small reusable widgets: tray icon image, glyph icons, switch, hotkey box, recording indicator."""
import time

from PySide6.QtCore import QPointF, QRectF, Qt, QTimer, Signal
from PySide6.QtGui import QColor, QCursor, QFont, QGuiApplication, QIcon, QPainter, QPalette, QPen, QPixmap
from PySide6.QtWidgets import QAbstractButton, QLineEdit, QToolTip, QWidget

from ..hotkeys import MODS, VK_NAMES, combo_name, display
from ..winapi import MODIFIER_VKS

ICON_FONT = "Segoe Fluent Icons"
FA_DIGITS = str.maketrans("0123456789", "۰۱۲۳۴۵۶۷۸۹")


def cursor_screen_geo():
    """Usable area of the screen the mouse is on."""
    screen = QGuiApplication.screenAt(QCursor.pos()) or QGuiApplication.primaryScreen()
    return screen.availableGeometry()


def copy_text(text):
    QGuiApplication.clipboard().setText(text)
    QToolTip.showText(QCursor.pos(), "کپی شد")


def make_icon(color, size=64) -> QPixmap:
    """Round microphone badge; the color shows the app state."""
    pm = QPixmap(size, size)
    pm.fill(Qt.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.Antialiasing)
    s = size / 64
    p.setPen(Qt.NoPen)
    p.setBrush(QColor(color))
    p.drawEllipse(QRectF(1, 1, size - 2, size - 2))
    p.setBrush(Qt.white)
    p.drawRoundedRect(QRectF(24 * s, 11 * s, 16 * s, 26 * s), 8 * s, 8 * s)
    p.setPen(QPen(QColor("white"), max(2.0, 4 * s), Qt.SolidLine, Qt.RoundCap))
    p.setBrush(Qt.NoBrush)
    p.drawArc(QRectF(17 * s, 20 * s, 30 * s, 25 * s), 180 * 16, 180 * 16)
    p.drawLine(QPointF(32 * s, 45 * s), QPointF(32 * s, 52 * s))
    p.drawLine(QPointF(24 * s, 52 * s), QPointF(40 * s, 52 * s))
    p.end()
    return pm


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
