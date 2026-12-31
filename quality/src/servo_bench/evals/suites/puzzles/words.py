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
    small = "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen"
    small = (small + " fifteen sixteen seventeen eighteen nineteen").split()
    tens = "twenty thirty forty fifty sixty seventy eighty ninety".split()
    if n < 20:
        return small[n]
    if n < 100:
        return tens[n // 10 - 2] + (f"-{small[n % 10]}" if n % 10 else "")
    if n < 1000:
        return small[n // 100] + " hundred" + (f" and {right(n % 100)}" if n % 100 else "")
    rest = n % 1000
    link = " and " if rest < 100 else " "
    return right(n // 1000) + " thousand" + (link + right(rest) if rest else "")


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
