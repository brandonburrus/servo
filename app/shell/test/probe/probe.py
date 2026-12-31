"""Does macOS take the actions and titles of an app that is only signed for itself? Pictures and what the app wrote are in the log."""
import subprocess, sys, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from app import COMMAND, ESCAPE, RETURN, Screen, key, write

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
spotlight("Start Probe", "spotlight-action", True)
sh("open", "-a", "Shortcuts"); time.sleep(12); Screen().show("shortcuts-first"); key(RETURN); time.sleep(3)
key(45, COMMAND); time.sleep(5); write("Probe"); time.sleep(5); Screen().show("shortcuts-search")
sh("log", "show", "--last", "4m", "--style", "compact", "--predicate", '(process == "linkd" OR subsystem == "com.apple.appintents") AND eventMessage CONTAINS[c] "probe"', t=120)
log()
