import json
import math
from pathlib import Path

HERE = Path(__file__).parent
TARGET = 0
DATA = json.loads((HERE / "data.json").read_text())


def measure():
    tour = json.loads((HERE / "answer.json").read_text())
    if sorted(tour) != list(range(len(DATA))):
        raise ValueError("not each place once")
    return round(sum(math.dist(DATA[tour[n - 1]], DATA[tour[n]]) for n in range(len(tour))), 1)


def main() -> None:
    try:
        value = measure()
    except Exception as error:
        print(f"no value: {type(error).__name__}: {error}")
        return
    verdict = "good enough" if value <= TARGET else "not yet"
    print(f"value {value:g}, and {TARGET:g} is asked for: {verdict}")


main()
