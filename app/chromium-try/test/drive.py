"""Starts the app, speaks its lines, and watches its processes."""

import json
import re
import subprocess
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


class App:
    def __init__(self, app: Path, log: Path) -> None:
        self.events: list[dict] = []
        self.answers: dict[int, dict] = {}
        self.next = 0
        self.news = threading.Condition()
        self.errors = log.open("w")
        self.process = subprocess.Popen(
            [app / "Contents/MacOS/Chromium Try"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.errors,
            text=True,
        )
        threading.Thread(target=self.read, daemon=True).start()

    def read(self) -> None:
        for line in self.process.stdout:
            try:
                said = json.loads(line)
            except ValueError:
                continue
            with self.news:
                if "id" in said.get("message", {}):
                    self.answers[said["message"]["id"]] = said["message"]
                else:
                    self.events.append(said)
                self.news.notify_all()

    def say(self, **line: object) -> None:
        try:
            self.process.stdin.write(json.dumps(line) + "\n")
            self.process.stdin.flush()
        except BrokenPipeError:
            pass  # It ended. What was asked gets no answer, which is what the report says.

    def wait(self, name: str, seconds: float = 30, since: int = 0, **match: object) -> dict | None:
        """The first event of this name, or none when it does not come or the app has ended."""
        end = time.monotonic() + seconds
        with self.news:
            while True:
                for event in self.events[since:]:
                    if event.get("event") == name and match.items() <= event.items():
                        return event
                left = end - time.monotonic()
                if left <= 0 or (self.process.poll() is not None and left < seconds - 2):
                    return None
                self.news.wait(min(left, 0.5))

    def cdp(self, tab: str, method: str, seconds: float = 20, **params: object) -> dict:
        self.next += 1
        number = self.next
        self.say(do="cdp", tab=tab, message={"id": number, "method": method, "params": params})
        end = time.monotonic() + seconds
        with self.news:
            while number not in self.answers:
                left = end - time.monotonic()
                if left <= 0 or self.process.poll() is not None:
                    return {"error": f"no answer to {method}"}
                self.news.wait(min(left, 0.5))
            answer = self.answers.pop(number)
        return answer.get("result", answer)

    def script(self, tab: str, code: str, seconds: float = 20) -> object:
        answer = self.cdp(
            tab, "Runtime.evaluate", seconds, expression=code, awaitPromise=True, returnByValue=True
        )
        return answer.get("result", {}).get("value", answer)

    def processes(self) -> dict[int, str]:
        """The app and all that it started, with what each is for."""
        lines = subprocess.run(
            ["ps", "-axww", "-o", "pid=,ppid=,command="], capture_output=True, text=True, check=True
        ).stdout.splitlines()
        rows = [(int(a), int(b), c) for a, b, c in (line.split(None, 2) for line in lines if len(line.split(None, 2)) == 3)]
        found = {self.process.pid: "app"}
        for _ in range(3):
            for pid, parent, command in rows:
                if parent in found and pid not in found:
                    kind = re.search(r"--type=(\S+)", command)
                    sub = re.search(r"--utility-sub-type=(\S+)", command)
                    found[pid] = sub[1] if sub else kind[1] if kind else command.split("/")[-1][:40]
        return found

    def quit(self) -> dict:
        self.say(do="quit")
        try:
            code = self.process.wait(20)
        except subprocess.TimeoutExpired:
            self.process.kill()
            code = "had to be killed"
        self.errors.close()
        time.sleep(0.3)
        return {"code": code, "stopped": any(it.get("event") == "stopped" for it in self.events)}


class Connections:
    """Looks for connections that go anywhere but this computer, a few times each second."""

    def __init__(self, app: App) -> None:
        self.app, self.away, self.looks, self.on = app, set(), 0, True
        self.thread = threading.Thread(target=self.look, daemon=True)
        self.thread.start()

    def look(self) -> None:
        names, last = {}, 0.0
        while self.on and self.app.process.poll() is None:
            if time.monotonic() - last > 2:
                names, last = self.app.processes(), time.monotonic()
            pids = ",".join(map(str, names))
            out = subprocess.run(
                ["lsof", "-nP", "-i", "-a", "-p", pids, "-F", "pPn"], capture_output=True, text=True
            ).stdout
            self.looks += 1
            pid, kind = 0, ""
            for line in out.splitlines():
                if line[0] == "p":
                    pid = int(line[1:])
                elif line[0] == "P":
                    kind = line[1:]
                elif line[0] == "n":
                    far = line[1:].split("->")[-1]
                    if not far.startswith(("127.0.0.1:", "[::1]:")):
                        self.away.add(f"{names.get(pid, pid)}: {kind} {line[1:]}")
            time.sleep(0.2)

    def stop(self) -> dict:
        self.on = False
        self.thread.join(5)
        return {"looks": self.looks, "beyond this computer": sorted(self.away)}


def net_log(path: Path) -> dict:
    """Every host in Chromium's own record of its requests and of the names it looked up."""
    if not path.exists():
        return {"missing": True}
    text = path.read_text(errors="replace")
    asked = re.findall(r'"url":"((?:https?|wss?)://[^/"]+)', text)
    names = re.findall(r'"host":"([^"]+)"', text)
    count: dict[str, int] = {}
    for it in asked:
        count[it] = count.get(it, 0) + 1
    google = r'"url":"(https?://[^/"]*(?:google|gstatic|gvt1|youtube|doubleclick)[^"]*)'
    return {"asked": count, "at Google": sorted({it[:300] for it in re.findall(google, text)}), "names": sorted(set(names)), "looked up": text.count('HOST_RESOLVER_DNS_TASK'), "bytes": len(text)}
