"""Start the real app of Linux on a screen that nobody sees, and use its windows as an owner would.

    python3 test/linux.py <servo-agent-app> <servo>

It needs `xvfb`, `dbus`, `openbox`, `xdotool`, and `bubblewrap`, and does not run as root, as the app
doesn't either. The app gets a home folder and an environment of its own.
"""

import fcntl
import os
import pty
import shutil
import signal
import subprocess
import sys
import tempfile
import termios
import time
from pathlib import Path

LIMIT = 20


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
    return xdotool("getactivewindow", "getwindowname")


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
        xdotool("key", "Escape")
        code = it.wait(LIMIT)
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
    finally:
        for it in started:
            if it.poll() is None:
                it.kill()


def main():
    app, servo = (Path(it).resolve() for it in sys.argv[1:3])
    if sys.argv[3:] == ["--inside"]:
        wm = subprocess.Popen(["openbox"], stderr=subprocess.DEVNULL)
        try:
            until("there is a window manager", lambda: xdotool("get_desktop"))
            on_screen(app, os.environ["HOME"])
        finally:
            wm.kill()
        return
    with tempfile.TemporaryDirectory() as home:
        # The app uses the `servo` beside it, as in the package.
        beside = Path(home, "bin")
        beside.mkdir()
        shutil.copy(app, beside / "servo-app")
        shutil.copy(servo, beside / "servo")
        for it in beside.iterdir():
            it.chmod(0o700)
        inside = [sys.executable, __file__, beside / "servo-app", beside / "servo", "--inside"]
        screen = ["xvfb-run", "-a", "-s", "-screen 0 1400x900x24", "dbus-run-session", "--", *inside]
        env = {"HOME": home, "PATH": "/usr/bin:/bin", "SHELL": "/bin/bash", "LANG": "C.UTF-8", "NO_AT_BRIDGE": "1"}
        sys.exit(subprocess.run(screen, env=env).returncode)


if __name__ == "__main__":
    main()
