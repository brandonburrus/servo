// press <x> <y> <text>: a real click and real keys, as from a hand.
import CoreGraphics
import Foundation
let words = CommandLine.arguments
let at = CGPoint(x: Double(words[1])!, y: Double(words[2])!)
for kind in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
  CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: at, mouseButton: .left)!
    .post(tap: .cghidEventTap)
  usleep(80_000)
}
usleep(300_000)
for letter in words[3].utf16 {
  for down in [true, false] {
    let event = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)!
    var unit = letter
    event.keyboardSetUnicodeString(stringLength: 1, unicodeString: &unit)
    event.post(tap: .cghidEventTap)
    usleep(20_000)
  }
}
