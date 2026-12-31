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


def run(code, where=HERE):
    done = subprocess.run(
        [sys.executable, "-W", "ignore", *code], capture_output=True, timeout=60, cwd=where
    )
    if done.returncode:
        raise ValueError(done.stderr.decode(errors="replace").strip()[-300:])
    return done.stdout


def measure():
    with tempfile.TemporaryDirectory() as alone:
        copy = shutil.copy(ANSWER, alone)
        said = run([copy], alone).decode()
    if said != DATA:
        at = next((n for n, (a, b) in enumerate(zip(said, DATA, strict=False)) if a != b), None)
        raise ValueError(f"other text from character {at}, {len(said)} and not {len(DATA)} long")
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
