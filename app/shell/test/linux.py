"""Start the real app of Linux on a screen that nobody sees, and use its windows as an owner would.

    python3 test/linux.py <servo-agent-app> <servo>
    python3 test/linux.py installed

The second one uses the app of the installed package.

It needs `xvfb`, `dbus`, `openbox`, `xdotool`, `bubblewrap`, and `python3-gi`, and does not run as root, as the app
doesn't either. The app gets a home folder and an environment of its own.
"""

import fcntl
import json
import os
import pty
import shutil
import signal
import subprocess
import sys
import tempfile
import termios
import threading
import time
from pathlib import Path

LIMIT = 20
# Where the button of the line for an update is: thousandths of the window's width, and points over its end.
BUTTON = (701, 67)


def until(what, holds, limit=LIMIT):
    end = time.monotonic() + limit
    while True:
        found = holds()
        if found:
            return found
        if time.monotonic() > end:
            raise SystemExit(f"never: {what}")
        time.sleep(0.05)


def below(process):
    """The programs that run below a process, by their number."""
    found = {}
    for task in Path(f"/proc/{process}/task").glob("*/children"):
        try:
            children = task.read_text().split()
        except OSError:
            continue
        for child in children:
            try:
                found[int(child)] = Path(f"/proc/{child}/cmdline").read_bytes().decode(errors="replace").split("\0")[:-1]
            except OSError:
                continue
            found |= below(child)
    return found


def named(process, name):
    """The processes below one that are the program `name`, or a `servo` that was told to be `name`."""
    return [it for it, line in below(process).items() if line and (Path(line[0]).name == name or line[1:] == [name])]


def users(process):
    return os.readlink(f"/proc/{process}/ns/user")


def xdotool(*args):
    return subprocess.run(["xdotool", *args], capture_output=True, text=True).stdout.strip()


def in_front():
    """The name of the window that has the keyboard. The window manager calls one active a moment before it has."""
    active = xdotool("getactivewindow")
    return xdotool("getwindowname", active) if active and xdotool("getwindowfocus") == active else ""


def press(key, window, other):
    """Press a key until `other` is in front of `window`, whose page may have to be read first."""
    def moves():
        if in_front() == window:
            xdotool("key", key)
            time.sleep(0.5)
        return in_front() == other
    until(f"{key} leads from {window} to {other}", moves)


def on_screen(app, home):
    started = []

    def start(*args, **env):
        it = subprocess.Popen([app, *args], env={**os.environ, **env}, stderr=subprocess.PIPE, text=True)
        started.append(it)
        return it

    def refuses(says, *args, **env):
        # It also says so in a window, which waits for the owner.
        it = start(*args, **env)
        until(f"a window says {says!r}", lambda: in_front() == "Servo")

        def ends():
            # The window that is in front may still be that of the last one.
            xdotool("key", "Escape")
            time.sleep(0.2)
            return it.poll() is not None
        until("Escape closes it, and ends the app", ends)
        code = it.returncode
        said = it.stderr.read()
        assert code == 2 and says in said, (code, said)

    try:
        refuses("one folder", "--inspect")
        refuses("one folder", "a", "b")
        refuses("not a folder", "nowhere")
        # So it starts itself again when its page has none.
        refuses("sandbox", SERVO_APP_LACKS_SANDBOX="1")
        without = Path(home, "without")
        without.mkdir()
        (without / "bwrap").write_text("#!/bin/sh\necho no namespaces >&2\nexit 1\n")
        (without / "bwrap").chmod(0o700)
        refuses("sandbox", PATH=f"{without}:{os.environ['PATH']}")
        print("it refuses what it can't start with")

        project = Path(home, "project")
        project.mkdir()
        # What would turn the sandbox off is taken away.
        one = start(str(project), WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS="1", WEBKIT_INSPECTOR_SERVER="127.0.0.1:1")
        until("the window is in front", lambda: in_front() == "Servo")
        # The page asks for it, so the page runs and reaches the shell.
        until("the page has its `servo rpc`", lambda: named(one.pid, "rpc"))
        pages = named(one.pid, "WebKitWebProcess")
        assert pages and all(users(it) != users(one.pid) for it in pages), "the page is not in a sandbox"
        environment = Path(f"/proc/{one.pid}/environ").read_bytes()
        assert b"DANGEROUS" not in environment and b"INSPECTOR" not in environment
        print("the page runs in a sandbox, and has a `servo rpc`")

        press("ctrl+comma", "Servo", "Settings")
        press("ctrl+w", "Settings", "Servo")
        assert one.poll() is None, "the app ended with the settings"
        print("the keys open and close the settings")

        assert start(str(project)).wait(LIMIT) == 0
        assert one.poll() is None
        print("a second start goes to the first")

        rpc = named(one.pid, "rpc")
        for page in named(one.pid, "WebKitWebProcess"):
            os.kill(page, signal.SIGKILL)
        until("the page is loaded again", lambda: set(named(one.pid, "rpc")) - set(rpc))
        print("a page that crashed is loaded again")

        rpc = named(one.pid, "rpc")
        xdotool("key", "ctrl+w")
        assert one.wait(LIMIT) == 0
        until("`servo rpc` ends with the app", lambda: not any(Path(f"/proc/{it}").exists() for it in rpc))
        size = Path(home, ".local/share/dev.getservo.app/window.json")
        assert size.is_file() and size.stat().st_mode & 0o077 == 0, "the size is kept for the owner alone"
        print("closing the window ends the app")

        # As an owner starts it from a terminal, which its login shell must not take.
        terminal, its = pty.openpty()
        shell = subprocess.Popen(["bash", "--norc", "-i"], stdin=its, stdout=its, stderr=its, start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
        started.append(shell)
        os.write(terminal, f"{app} &\n".encode())
        two = until("the app has its `servo rpc`", lambda: [it for it in named(shell.pid, "servo-app") if named(it, "rpc")])[0]
        until("the window is in front", lambda: in_front() == "Servo")
        assert Path(f"/proc/{two}/stat").read_text().rsplit(")")[-1].split()[0] != "T", "the app is stopped"
        print("it can be started from a terminal, in the background")

        for page in named(two, "WebKitWebProcess"):
            os.kill(page, signal.SIGSTOP)
        xdotool("key", "alt+F4")
        until("the app ends, though its page hangs", lambda: not named(shell.pid, "servo-app"))
        print("a page that hangs does not hold the window open")

        until("no window is left", lambda: in_front() != "Servo")
        assert subprocess.run([Path(app).with_name("servo"), "app"], cwd=project).returncode == 0
        until("`servo app` opens the window", lambda: in_front() == "Servo")
        xdotool("key", "alt+F4")
        # It runs below no process of the test.
        until("the app ends", lambda: subprocess.run(["pgrep", "--runstates", "D,R,S", "-x", "servo-app"], capture_output=True).returncode == 1)
        print("`servo app` opens it")
    finally:
        for it in started:
            if it.poll() is None:
                it.kill()


def with_a_session(app, home):
    """Have a scripted model ask for a command while the owner looks elsewhere."""
    here = Path(__file__).parent
    script = Path(home, "script.json")
    script.write_text(json.dumps([{"text": "One moment please.", "pause": 1, "run": ["touch secret-file"]}, {"text": "Then another way.", "pause": 1, "run": ["touch secret-file"]}]))
    settings = Path(home, ".servo")
    settings.mkdir(exist_ok=True)
    (settings / "config.json").write_text(json.dumps({"permissions": {"mode": "manual"}, "sandbox": {"mode": "none"}}))
    project = Path(home, "shop")
    project.mkdir()
    # A project that the app has already, so it asks nothing first.
    kept = Path(home, ".local/share/dev.getservo.app/workspaces.json")
    kept.parent.mkdir(parents=True, exist_ok=True)
    kept.write_text(json.dumps({"roots": [str(project)], "sessions": [], "closed": []}))
    pipes = {"stdin": subprocess.PIPE, "stdout": subprocess.PIPE, "text": True}
    model = subprocess.Popen([sys.executable, here.parent.parent / "page/test/model.py", script], **pipes)
    desktop = subprocess.Popen([sys.executable, here / "notifications.py"], **pipes)
    said = []
    threading.Thread(target=lambda: said.extend(map(json.loads, desktop.stdout)), daemon=True).start()
    env = {
        "SERVO_MODEL": "mock/scenario", "SERVO_BASE_URL": f"http://127.0.0.1:{model.stdout.readline().strip()}/v1",
        "SERVO_API_KEY_ENV": "MOCK_API_KEY", "MOCK_API_KEY": "scenario-key", "SERVO_MODELS_DEV_URL": "",
    }
    until("the service is there", lambda: said)
    it = subprocess.Popen([app, str(project)], env={**os.environ, **env})
    asked = Path(home, "asked.jsonl")

    def given():
        return [one for one in said if "title" in one]

    def sends(text, requests):
        """Type a message until the model has it, since the page may have to be read first."""
        def goes():
            if in_front() == "Servo":
                xdotool("type", text)
                xdotool("key", "Return")
            time.sleep(1)
            return asked.exists() and len(asked.read_text().splitlines()) >= requests
        until("the model is asked", goes)

    try:
        until("the window is in front", lambda: in_front() == "Servo")
        until("it has its `servo rpc`", lambda: named(it.pid, "rpc"))
        time.sleep(1)
        sends("<b>touch</b> it", 1)
        press("ctrl+comma", "Servo", "Settings")
        one = until("it says that a session waits", given)[0]
        assert one["acts"] == ["default", "Open", "no", "No", "open", "Open"], one
        assert one["body"] == "Needs you: permission" and "secret" not in json.dumps(one) and one["urgency"] == 1, one
        time.sleep(1.2)
        desktop.stdin.write(f"{one['number']} no\n")
        desktop.stdin.flush()
        two = until("the session goes on, and waits again", lambda: given()[1:])[0]
        assert not (project / "secret-file").exists()
        print("a notification says what a session wants, and refuses it")

        desktop.stdin.write(f"{two['number']} default\n")
        desktop.stdin.flush()
        until("a click brings the window", lambda: in_front() == "Servo")
        print("a click on one opens the session")
    finally:
        for one in (it, model, desktop):
            one.kill()


def updates(app, home):
    """Install an update with the line in the window, and start the app again. Only `pkexec` is a stand-in."""
    version = subprocess.run([Path(app).with_name("servo"), "--version"], capture_output=True, text=True).stdout.strip()
    kept = Path(home, ".local/share/dev.getservo.app/update.json")
    kept.write_text(json.dumps({"at": int(time.time()), "by": version, "found": "99.0.0"}))
    kept.with_name("workspaces.json").write_text(json.dumps({"roots": [str(Path(home, "project"))], "sessions": [], "closed": []}))
    stand_in, told = Path(home, "stand-in"), Path(home, "told")
    stand_in.mkdir()
    # The first time the owner closes the window that asks for the password.
    (stand_in / "pkexec").write_text(f'#!/bin/sh\necho "$@" >> {told}\n[ "$(wc -l < {told})" -gt 1 ] || exit 126\n')
    (stand_in / "pkexec").chmod(0o700)
    env = {"PATH": f"{stand_in}:{os.environ['PATH']}", "SERVO_MODEL": "mock/scenario", "SERVO_BASE_URL": "http://127.0.0.1:1/v1",
           "SERVO_API_KEY_ENV": "MOCK_API_KEY", "MOCK_API_KEY": "scenario-key", "SERVO_MODELS_DEV_URL": ""}
    one = subprocess.Popen([app, str(Path(home, "project"))], env={**os.environ, **env})

    def clicks(holds):
        """Click where the line's button is, over the tip of a new session, until that has done something."""
        def once():
            if in_front() == "Servo":
                where = xdotool("getactivewindow", "getwindowgeometry", "--shell").split()
                x, y, width, height = (int(it.split("=")[1]) for it in where[1:5])
                xdotool("mousemove", str(x + BUTTON[0] * width // 1000), str(y + height - BUTTON[1]), "click", "1")
            time.sleep(0.7)
            return holds()
        return once

    try:
        before = until("it has its `servo rpc`", lambda: named(one.pid, "rpc"))
        until("the line installs the update", clicks(lambda: told.exists() and len(told.read_text().splitlines()) >= 2))
        assert set(told.read_text().splitlines()) == {"--disable-internal-agent /usr/lib/servo-agent-app/update"}
        # The same process is the new version's now.
        after = until("the app starts again", clicks(lambda: set(named(one.pid, "rpc")) - set(before)))
        assert one.poll() is None and after
        until("its window is there", lambda: in_front() == "Servo")
        print("the line in the window installs an update, and starts the app again")
    finally:
        one.kill()


def ends(servo, env):
    """End the sessions that the app left at work, which go on without it."""
    listed = subprocess.run([servo, "session", "ls", "--all", "--json"], env=env, capture_output=True, text=True).stdout
    for line in listed.splitlines():
        subprocess.run([servo, "session", "stop", json.loads(line)["id"]], env=env, capture_output=True)


def main():
    installed = sys.argv[1:] == ["installed"]
    app, servo = (Path(it).resolve() for it in (["/usr/bin/servo-app", "/usr/bin/servo"] if installed else sys.argv[1:3]))
    if sys.argv[3:] == ["--inside"]:
        # It answers before it has started, and a window that opens meanwhile never gets the keyboard.
        ready = Path(os.environ["HOME"], "ready")
        wm = subprocess.Popen(["openbox", "--startup", f"touch {ready}"], stderr=subprocess.DEVNULL)
        try:
            until("there is a window manager", ready.exists)
            on_screen(app, os.environ["HOME"])
            if Path("/usr/lib/servo-agent-app/update").exists():
                updates(app, os.environ["HOME"])
            with_a_session(app, os.environ["HOME"])
        finally:
            wm.kill()
        return
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as home:
        # The app uses the `servo` beside it, as in the package.
        beside = Path(home, "bin")
        beside.mkdir()
        if not installed:
            app, servo = shutil.copy(app, beside / "servo-app"), shutil.copy(servo, beside / "servo")
            for it in beside.iterdir():
                it.chmod(0o700)
        inside = [sys.executable, __file__, app, servo, "--inside"]
        screen = ["xvfb-run", "-a", "-s", "-screen 0 1400x900x24", "dbus-run-session", "--", *inside]
        env = {"HOME": home, "PATH": "/usr/bin:/bin", "SHELL": "/bin/bash", "LANG": "C.UTF-8", "NO_AT_BRIDGE": "1"}
        try:
            sys.exit(subprocess.run(screen, env=env).returncode)
        finally:
            ends(servo, env)


if __name__ == "__main__":
    main()
