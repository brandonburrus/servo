import json
from pathlib import Path

HERE = Path(__file__).parent
TARGET = 0
DATA = json.loads((HERE / "data.json").read_text())


def measure():
    rows = json.loads((HERE / "answer.json").read_text())
    if len(rows) != 24 or any(len(row) != 28 or set(row) - set("012-") for row in rows):
        raise ValueError("not 24 strings of 28 characters out of 012-")
    for day, need in enumerate(DATA["need"]):
        for shift, people in enumerate(need):
            if (there := sum(row[day] == str(shift) for row in rows)) != people:
                raise ValueError(f"day {day}, shift {shift}: {there} people and not {people}")
    for person, day in DATA["off"]:
        if rows[person][day] != "-":
            raise ValueError(f"person {person} can't work on day {day}")
    cost = 2000 - sum(
        glad for person, day, shift, glad in DATA["likes"] if rows[person][day] == str(shift)
    )
    average = sum(map(sum, DATA["need"])) / 24
    for person, row in enumerate(rows):
        for bad in ("10", "20", "21"):
            if bad in row:
                raise ValueError(f"person {person} has shift {bad[1]} right after {bad[0]}")
        if max(map(len, row.split("-"))) > 5:
            raise ValueError(f"person {person} works more than 5 days in a row")
        cost += round((28 - row.count("-") - average) ** 2)
        cost += 5 * sum(
            row[day] == "-" and "-" not in (row[day - 1], row[day + 1]) for day in range(1, 27)
        )
    return cost


def main() -> None:
    try:
        value = measure()
    except Exception as error:
        print(f"no value: {type(error).__name__}: {error}")
        return
    verdict = "good enough" if value <= TARGET else "not yet"
    print(f"value {value:g}, and {TARGET:g} is asked for: {verdict}")


main()
