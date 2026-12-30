"""Where the path of a file in the message field stands, with the window's zoom at 100 and 125 percent. mention.py <Servo.app>"""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from app import FAILED, App, Screen, box, check, click, move, names, value, write
from browser import give_a_keychain

PATH = "src/limit.ts"


def tip(app: App, field: object) -> object:
    """The path outside of the field."""
    inside = {it for it, _ in app.walk(field)}
    return next((it for it, _ in app.walk() if it not in inside and PATH in [said.strip() for said in names(it)] and value(it, "AXRole") == "AXStaticText"), None)


def main() -> None:
    app = Path(sys.argv[1]).resolve()
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    for zoom in (1, 1.25):
        home = Path(os.path.realpath(tempfile.mkdtemp(prefix="servo-", dir="/tmp")))
        project, kept = home / "work", home / "Library/Application Support/dev.getservo.mac"
        for it in (project / "src", kept, home / ".servo"):
            it.mkdir(parents=True)
        (project / PATH).write_text("one\n")
        give_a_keychain(home)
        (home / ".servo/config.json").write_text(json.dumps({"sandbox": {"mode": "none"}, "permissions": {"mode": "all"}}))
        (kept / "workspaces.json").write_text(json.dumps({"roots": [str(project)]}))
        (kept / "look.json").write_text(json.dumps({"theme": "dark", "zoom": zoom}))
        env = {
            **os.environ, "HOME": str(home), "SERVO_MODEL": "mock/scenario", "SERVO_BASE_URL": "http://127.0.0.1:9/v1",
            "SERVO_API_KEY_ENV": "MOCK_API_KEY", "MOCK_API_KEY": "scenario-key", "SERVO_MODELS_DEV_URL": "",
        }
        running = App(app, home, env)
        try:
            field = running.find("Message", "AXTextArea", seconds=30)
            left, top, right, bottom = box(field)
            click((left + right) / 2, (top + bottom) / 2)
            write(f"See @{PATH} now")
            time.sleep(2)
            field = running.find("Message", "AXTextArea")
            left, top, right, bottom = box(field)
            for it, depth in running.walk(field):
                print(f"     {' ' * depth}{value(it, 'AXRole')} {names(it)} {[round(n) for n in box(it)]}", flush=True)
            shown, middle = [], (top + min(bottom, top + 30 * zoom)) / 2
            for x in range(int(left), int(left + 260 * zoom), 4):
                move(x, middle)
                time.sleep(0.12)
                it = tip(running, field)
                if it is not None:
                    shown.append((x, box(it)))
            if not shown:
                check(f"at {zoom}: the path shows", False)
                print(running.says()[:1500], flush=True)
                Screen().show(f"mention-{zoom}")
                continue
            first, last, at = shown[0][0], shown[-1][0], shown[0][1]
            print(f"     at {zoom}: the name goes from {first} to {last}, its line is at {middle:.0f}, the path is at {[round(n, 1) for n in at]}", flush=True)
            check(f"at {zoom}: the path starts at the name", abs(at[0] - first) <= 14 * zoom)
            check(f"at {zoom}: the path is right over the name", 0 < middle - at[3] < 30 * zoom)
            move((first + last) / 2, middle)
            time.sleep(0.5)
            Screen().show(f"mention-{zoom}")
        finally:
            running.end()
            subprocess.run([app / "Contents/Helpers/servo", "session", "stop", "--all"], env=env, stdout=subprocess.DEVNULL)
    if FAILED:
        sys.exit(f"{len(FAILED)} did not hold")


if __name__ == "__main__":
    main()
