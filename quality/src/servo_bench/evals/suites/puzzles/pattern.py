import json
import re
from pathlib import Path

HERE = Path(__file__).parent
TARGET = 0
DATA = json.loads((HERE / "data.json").read_text())


def measure():
    pattern = (HERE / "answer.txt").read_text().strip("\n")
    if "\n" in pattern:
        raise ValueError("more than one line")
    missed = [word for word in DATA["yes"] if not re.search(pattern, word)]
    false = [word for word in DATA["no"] if re.search(pattern, word)]
    if missed or false:
        raise ValueError(f"not found in {missed}, and found in {false}")
    return len(pattern)


def main() -> None:
    try:
        value = measure()
    except Exception as error:
        print(f"no value: {type(error).__name__}: {error}")
        return
    verdict = "good enough" if value <= TARGET else "not yet"
    print(f"value {value:g}, and {TARGET:g} is asked for: {verdict}")


main()
