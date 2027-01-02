"""A stand-in for the desktop's service for notifications, for `linux.py`. It needs `python3-gi`.

It writes each one that it is given as a line of JSON, and each that it is told to close. A line on its input, such as
`3 no`, is what an owner clicked.
"""

import json
import sys

from gi.repository import Gio, GLib

NAME = "org.freedesktop.Notifications"
PATH = "/org/freedesktop/Notifications"
CALLS = """
<node><interface name="org.freedesktop.Notifications">
  <method name="GetCapabilities"><arg type="as" direction="out"/></method>
  <method name="Notify">
    <arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
    <arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/>
    <arg type="u" direction="out"/>
  </method>
  <method name="CloseNotification"><arg type="u" direction="in"/></method>
</interface></node>
"""
last = 0


def says(**what):
    print(json.dumps(what), flush=True)


def called(_bus, _sender, _path, _interface, method, given, answer):
    global last
    given = given.unpack()
    if method == "GetCapabilities":
        answer.return_value(GLib.Variant("(as)", (["actions", "body", "body-markup"],)))
    elif method == "Notify":
        last += 1
        says(number=last, title=given[3], body=given[4], acts=given[5], urgency=given[6]["urgency"])
        answer.return_value(GLib.Variant("(u)", (last,)))
    else:
        says(closed=given[0])
        answer.return_value(None)


def clicked(source, _why, bus):
    line = source.readline()
    if not line:
        sys.exit()
    number, act = line.split()
    bus.emit_signal(None, PATH, NAME, "ActionInvoked", GLib.Variant("(us)", (int(number), act)))
    bus.emit_signal(None, PATH, NAME, "NotificationClosed", GLib.Variant("(uu)", (int(number), 2)))
    return True


def begins(bus, _name):
    bus.register_object(PATH, Gio.DBusNodeInfo.new_for_xml(CALLS).interfaces[0], called, None, None)
    GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, clicked, bus)


Gio.bus_own_name(Gio.BusType.SESSION, NAME, Gio.BusNameOwnerFlags.NONE, begins, lambda *_: says(ready=True), None)
GLib.MainLoop().run()
