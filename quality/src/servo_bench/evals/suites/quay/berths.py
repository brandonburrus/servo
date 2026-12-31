from fractions import Fraction
from typing import Any


def _fits(ship: dict[str, Any], berth: dict[str, Any]) -> bool:
    def exact(value: float) -> Fraction:
        return Fraction(str(value))

    longer = exact(berth["length"]) * 10 >= exact(ship["length"]) * 11
    return longer and exact(berth["depth"]) >= exact(ship["draft"]) + 1


def assign(
    ships: list[dict[str, Any]], berths: list[dict[str, Any]]
) -> dict[str, tuple[str, int] | None]:
    taken: dict[str, list[tuple[int, int]]] = {berth["name"]: [] for berth in berths}
    out: dict[str, tuple[str, int] | None] = {}
    ranked = sorted(berths, key=lambda b: (b["length"], b["depth"], b["name"]))

    def is_free(name: str, start: int, end: int) -> bool:
        return all(end + 1 <= other[0] or other[1] + 1 <= start for other in taken[name])

    for ship in sorted(
        ships, key=lambda s: (s.get("berth") is None, s["from"], -s["length"], s["name"])
    ):
        booked = ship.get("berth")
        fit = [b["name"] for b in ranked if _fits(ship, b) and booked in (None, b["name"])]
        out[ship["name"]] = None
        for wait in range(7):
            start, end = ship["from"] + wait, ship["to"] + wait
            free = next((name for name in fit if is_free(name, start, end)), None)
            if free is not None:
                taken[free].append((start, end))
                out[ship["name"]] = (free, wait)
                break
    return out
