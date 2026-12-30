# berths

`assign(ships: list[dict], berths: list[dict]) -> dict[str, tuple[str, int] | None]`

Which ship lies where. A ship is `{"name": "Petrel", "length": 40, "draft": 5, "from": 8, "to": 14}`, with whole hours since the start of the week, and perhaps `"berth": "B2"` when it has booked one. A berth is `{"name": "B2", "length": 60, "depth": 7}`. Lengths and depths are in meters and can be fractions.

- The ships that booked a berth get theirs first, before all others. Among those that did, and then among the others, it goes by `from`, then the longer ship first, then by name.
- A ship fits a berth when the berth is at least 10 percent longer than the ship and at least 1 meter deeper than its draft.
- Between two ships at one berth there is at least one hour in which it is empty. A ship that leaves at 14 lets the next one come at 15.
- A ship gets the shortest berth that fits and is free. When two are as short, it is the one with less depth, and then by name.
- A ship for which no fitting berth is free waits. It comes and leaves as many whole hours later as are needed until one is, up to 6. A ship never waits when a berth that fits is free, even if a better one would be free soon.
- A ship that booked a berth waits for that one alone, up to 6 hours too. When it does not fit there, or still has none after that, it gets no other.
- The result says for each ship the name of its berth and how many hours it waits, or `None`.
