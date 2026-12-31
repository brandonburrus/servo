"""Does macOS take the actions and titles of an app that is only signed for itself? Pictures and what the app wrote are in the log."""
import subprocess, sys, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import Quartz
from app import COMMAND, ESCAPE, RETURN, App, Screen, box, click, key, move, write

def sh(*a, t=60):
    try:
        it = subprocess.run(a, capture_output=True, text=True, timeout=t)
        print("$", *a, "\n", (it.stdout + it.stderr)[-6000:], flush=True)
    except subprocess.TimeoutExpired:
        print("$", *a, "took too long", flush=True)
log = lambda: print("PROBE LOG\n" + (Path("/tmp/probe.log").read_text() if Path("/tmp/probe.log").exists() else "nothing"), flush=True)
app = "/Applications/Probe.app"
sh("codesign", "-dvv", app)
sh("find", app)
sh("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister", "-f", app)
sh("open", app); time.sleep(15); log()
sh("mdutil", "-s", "/")
SPACE = 49
def spotlight(words, name, enter=False):
    key(SPACE, COMMAND); time.sleep(2); write(words); time.sleep(5); Screen().show(name)
    if enter:
        key(RETURN); time.sleep(4); Screen().show(name + "-after"); key(RETURN); time.sleep(4); Screen().show(name + "-after2")
    key(ESCAPE); key(ESCAPE); key(ESCAPE); time.sleep(1); log()
spotlight("Zanzibar", "spotlight-title")
spotlight("Start Probe", "spotlight-action")
sh("open", "-a", "Shortcuts"); time.sleep(12)
key(45, COMMAND); time.sleep(5)
click(855, 105); write("Probe"); time.sleep(5); Screen().show("shortcuts-search")
it = App.__new__(App)
it.is_process(int(subprocess.run(["pgrep", "-x", "Shortcuts"], capture_output=True, text=True).stdout.split()[0]))
print("SAYS", it.says()[:3000], flush=True)
row = it.find("Start a Probe Session", seconds=5) or it.find("Start Probe", seconds=2)
print("ROW", row, flush=True)
if row is not None:
    l, t, r, b = box(row)
    x, y = (l + r) / 2, (t + b) / 2
    move(x, y)
    for n in (1, 2):
        for kind in (Quartz.kCGEventLeftMouseDown, Quartz.kCGEventLeftMouseUp):
            e = Quartz.CGEventCreateMouseEvent(None, kind, (x, y), Quartz.kCGMouseButtonLeft)
            Quartz.CGEventSetIntegerValueField(e, Quartz.kCGMouseEventClickState, n)
            Quartz.CGEventPost(Quartz.kCGHIDEventTap, e); time.sleep(0.05)
time.sleep(4); Screen().show("shortcuts-added")
key(15, COMMAND); time.sleep(8); Screen().show("shortcuts-ran"); log()
sh("shortcuts", "list")
names = subprocess.run(["shortcuts", "list"], capture_output=True, text=True).stdout.split("\n")
sh("sh", "-c", f"time shortcuts run '{names[0]}' | cat", t=60); log()
Path("/tmp/probe-long").write_text("")
sh("sh", "-c", f"time shortcuts run '{names[0]}' | cat", t=200); Screen().show("shortcuts-long"); log()
sh("codesign", "-dvv", app)
sh("log", "show", "--last", "7m", "--style", "compact", "--predicate", '(process == "linkd" OR subsystem == "com.apple.appintents") AND (eventMessage CONTAINS[c] "probe" OR eventMessage CONTAINS[c] "AppleEvent")', t=120)
time.sleep(60)
sh("osascript", "-e", 'tell application id "dev.getservo.probe" to get name')
key(RETURN); spotlight("Start Probe", "spotlight-action-later"); spotlight("Probe Session", "spotlight-intent-later")
