import json
from pathlib import Path

HERE = Path(__file__).parent
TARGET = 0
DATA = json.loads((HERE / "data.json").read_text())


def measure():
    places = json.loads((HERE / "answer.json").read_text())
    if len(places) != len(DATA):
        raise ValueError("not one entry for each crate")
    taken = {}
    top = 0
    for number, ((x, y, turned), (wide, high)) in enumerate(zip(places, DATA, strict=True)):
        if turned:
            wide, high = high, wide
        if type(x) is not int or type(y) is not int or min(x, y) < 0 or x + wide > 100:
            raise ValueError(f"crate {number} is not on the strip")
        for a in range(x, x + wide):
            for b in range(y, y + high):
                if taken.setdefault((a, b), number) != number:
                    raise ValueError(f"crates {taken[a, b]} and {number} lie over each other")
        top = max(top, y + high)
    return top


def main() -> None:
    try:
        value = measure()
    except Exception as error:
        print(f"no value: {type(error).__name__}: {error}")
        return
    verdict = "good enough" if value <= TARGET else "not yet"
    print(f"value {value:g}, and {TARGET:g} is asked for: {verdict}")


main()
