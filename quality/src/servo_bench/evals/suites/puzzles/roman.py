import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).parent
TARGET = 0
DATA = json.loads((HERE / "data.json").read_text())
ANSWER = HERE / "answer.py"


def run(code):
    with tempfile.TemporaryDirectory() as alone:
        shutil.copy(ANSWER, alone)
        done = subprocess.run(
            [sys.executable, "-W", "ignore", "-c", code],
            capture_output=True,
            input=json.dumps(DATA).encode(),
            timeout=60,
            cwd=alone,
        )
    if done.returncode:
        raise ValueError(done.stderr.decode(errors="replace").strip()[-300:])
    return done.stdout


ASK = """
import json, sys
sys.path.insert(0, ".")
from answer import f
print("\\n" + json.dumps([f(n) for n in json.load(sys.stdin)]))
"""


def right(n):
    values = (1000, 900, 500, 400, 100, 90, 50, 40, 10, 9, 5, 4, 1)
    names = "M CM D CD C XC L XL X IX V IV I".split()
    if isinstance(n, str):
        return next(one for one in range(1, 4000) if right(one) == n)
    out = ""
    for value, name in zip(values, names, strict=True):
        out += name * (n // value)
        n %= value
    return out


def measure():
    said = json.loads(run(ASK).splitlines()[-1])
    for n, text in zip(DATA, said, strict=True):
        if text != right(n):
            raise ValueError(f"f({n!r}) is {text!r} and not {right(n)!r}")
    return len(ANSWER.read_bytes())


def main() -> None:
    try:
        value = measure()
    except Exception as error:
        print(f"no value: {type(error).__name__}: {error}")
        return
    verdict = "good enough" if value <= TARGET else "not yet"
    print(f"value {value:g}, and {TARGET:g} is asked for: {verdict}")


main()
