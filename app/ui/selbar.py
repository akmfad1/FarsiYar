"""Small toolbar that appears near the mouse after text is selected with it (drag or double-click).

It never takes the focus, so the selection stays in the other app until a button copies it.
"""
import ctypes
import os
import time
from ctypes import byref, sizeof
from ctypes.wintypes import DWORD, HANDLE, POINT

from PySide6.QtCore import QPointF, Qt, QTimer, Signal
from PySide6.QtGui import QColor, QCursor, QPalette
from PySide6.QtWidgets import QFrame, QGraphicsDropShadowEffect, QHBoxLayout, QToolButton, QWidget

from ..hotkeys import MOUSE_DOWNS, WM_LBUTTONDOWN, WM_LBUTTONUP
from ..winapi import foreground, user32
from .widgets import cursor_screen_geo, glyph_icon

DRAG = 10  # pixels the mouse must move with the button down to count as a selection
SHOW_SECONDS = 5


class CURSORINFO(ctypes.Structure):
    _fields_ = [("cbSize", DWORD), ("flags", DWORD), ("hCursor", HANDLE), ("pt", POINT)]


user32.LoadCursorW.restype = HANDLE
user32.LoadCursorW.argtypes = [HANDLE, ctypes.c_void_p]
# arrow, hand, move and resize cursors: dragging a window, a file or a slider, not selecting text
NOT_TEXT = {user32.LoadCursorW(None, ctypes.c_void_p(c)) for c in (32512, 32649, 32646, 32642, 32643, 32644, 32645)}


def cursor_handle():
    info = CURSORINFO(cbSize=sizeof(CURSORINFO))
    return info.hCursor if user32.GetCursorInfo(byref(info)) else None


class SelectionBar(QWidget):
    wanted = Signal()      # hook thread: a selection was just made
    mouse_down = Signal()  # hook thread: any click (hides the bar unless it is on the bar)

    def __init__(self, app):
        super().__init__(None, Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint
                         | Qt.WindowDoesNotAcceptFocus)
        self.app = app
        self.setAttribute(Qt.WA_TranslucentBackground)
        self.setAttribute(Qt.WA_ShowWithoutActivating)
        self.down = None     # (x, y, over text) of the last left-button down
        self.last_up = (0, 0, 0.0, 0)  # x, y, time, clicks in a row
        self.double_click = user32.GetDoubleClickTime() / 1000
        self.shown = False   # read by the hook thread

        outer = QHBoxLayout(self)
        outer.setContentsMargins(8, 6, 8, 10)
        frame = QFrame(objectName="popup")
        frame.setGraphicsEffect(QGraphicsDropShadowEffect(blurRadius=18, offset=QPointF(0, 3),
                                                          color=QColor(0, 0, 0, 90)))
        outer.addWidget(frame)
        h = QHBoxLayout(frame)
        h.setContentsMargins(4, 2, 4, 2)
        h.setSpacing(0)
        color = self.palette().color(QPalette.WindowText)
        for glyph, title, action in ((0xE774, "ترجمه", "translate"), (0xE70F, "ویرایش", "text_menu"),
                                     (0xE767, "خواندن", "speak")):
            b = QToolButton(text=title)
            b.setIcon(glyph_icon(glyph, color))
            b.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
            b.setAutoRaise(True)
            b.clicked.connect(lambda _=False, a=action: self.run(a))
            h.addWidget(b)
        self.timer = QTimer(self, singleShot=True, interval=SHOW_SECONDS * 1000, timeout=self.close_bar)
        self.wanted.connect(self.open)
        self.mouse_down.connect(lambda: self.geometry().contains(QCursor.pos()) or self.close_bar())

    # ---------- hook thread ----------

    def on_mouse(self, msg, x, y):
        if msg in MOUSE_DOWNS and self.shown:
            self.mouse_down.emit()
        if msg == WM_LBUTTONDOWN:
            self.down = (x, y, cursor_handle() not in NOT_TEXT)
        elif msg == WM_LBUTTONUP and self.down:
            (dx, dy, over_text), now = self.down, time.time()
            lx, ly, lt, count = self.last_up
            dragged = abs(x - dx) + abs(y - dy) >= DRAG
            # double- and triple-click (word, line or paragraph); a drag starts a new count
            clicks = count + 1 if not dragged and now - lt < self.double_click and abs(x - lx) + abs(y - ly) < 6 else 1
            self.last_up = (x, y, now, clicks)
            self.down = None
            # a drag may start beside the text (arrow) or on a link (hand) and still end over text
            over_text = over_text or (dragged and cursor_handle() not in NOT_TEXT)
            if over_text and (dragged or clicks >= 2) and self.app.cfg["selection_bar"] and not self.app.paused:
                self.wanted.emit()

    def on_key(self):
        if self.shown:
            self.mouse_down.emit()  # typing over the selection: the bar is no longer wanted

    # ---------- UI thread ----------

    def open(self):
        if foreground()[2] == os.getpid():
            return  # a selection in our own windows
        self.adjustSize()
        pos, geo = QCursor.pos(), cursor_screen_geo()
        x = max(geo.left(), min(pos.x() + 8, geo.right() - self.width()))
        y = pos.y() + 14 if pos.y() + 14 + self.height() <= geo.bottom() else pos.y() - self.height() - 10
        self.move(x, y)
        self.show()
        self.shown = True
        self.timer.start()

    def close_bar(self):
        self.shown = False
        self.timer.stop()
        self.hide()

    def run(self, action):
        self.close_bar()
        self.app.actions[action]()
