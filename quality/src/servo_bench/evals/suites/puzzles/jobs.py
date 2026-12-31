import json
from pathlib import Path

HERE = Path(__file__).parent
TARGET = 0
DATA = json.loads((HERE / "data.json").read_text())


def measure():
    order = json.loads((HERE / "answer.json").read_text())
    if sorted(order) != sorted(list(range(15)) * 10):
        raise ValueError("not each of the 15 jobs ten times")
    step, job, machine = [0] * 15, [0] * 15, [0] * 10
    for one in order:
        at, minutes = DATA[one][step[one]]
        step[one] += 1
        job[one] = machine[at] = max(job[one], machine[at]) + minutes
    return max(job)


def main() -> None:
    try:
        value = measure()
    except Exception as error:
        print(f"no value: {type(error).__name__}: {error}")
        return
    verdict = "good enough" if value <= TARGET else "not yet"
    print(f"value {value:g}, and {TARGET:g} is asked for: {verdict}")


main()
