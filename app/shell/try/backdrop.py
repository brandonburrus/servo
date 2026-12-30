"""A window of one color behind all others. Each line on stdin is a gray from 0 to 255, or nothing for the desktop."""

import sys
import threading

import AppKit
from PyObjCTools import AppHelper

app = AppKit.NSApplication.sharedApplication()
app.setActivationPolicy_(AppKit.NSApplicationActivationPolicyAccessory)
screen = AppKit.NSScreen.mainScreen()
window = AppKit.NSWindow.alloc().initWithContentRect_styleMask_backing_defer_(
    screen.frame(), AppKit.NSWindowStyleMaskBorderless, AppKit.NSBackingStoreBuffered, False
)
window.setLevel_(-1)
window.setIgnoresMouseEvents_(True)


def shows(word: str) -> None:
    if word:
        gray = int(word) / 255
        window.setBackgroundColor_(AppKit.NSColor.colorWithSRGBRed_green_blue_alpha_(gray, gray, gray, 1))
        window.orderFrontRegardless()
        window.display()
    else:
        window.orderOut_(None)


def reads() -> None:
    for line in sys.stdin:
        AppHelper.callAfter(shows, line.strip())
    AppHelper.callAfter(app.terminate_, None)


threading.Thread(target=reads, daemon=True).start()
AppHelper.runEventLoop()
