# repeats

`dates(rule: str, start: date, count: int) -> list[date]`

The first `count` days on which something repeats, in order. No day is before `start`.

A rule is one of these. Case does not matter, and there can be more than one space between words.

- `every 10 days`, counted from `start`, which is the first one. `every day` is the same as `every 1 days`.
- `every 2 weeks on mon, thu`. Weeks begin on Monday. The week that `start` is in is the first that counts, even when none of the weekdays is left in it. `every week on fri` is the same as `every 1 weeks on fri`. The weekdays can be in any order.
- `every 3 months on 15`. The month that `start` is in is the first that counts, even when the day is over. `every month on 31` is the same as `every 1 months on 31`. A month that is too short for the day has it on its last day.
- `every month on 2nd tue`, with `1st` to `5th`, or `last`. A month without a 5th one is left out, and it still counts as one of the months.

These can follow, each at most once and in this order:

- `or before`: a day that is a Saturday or Sunday moves to the Friday before it. It can move into the month before. What moves to before `start` is left out. When two days end up on the same one, it is there once.
- `except 2026-05-01, 2026-12-25`: these days are left out, and do not count. This looks at the days as they are after `or before`.
- `until 2026-12-31`: no day is after this one. There can then be fewer than `count`.

`ValueError` for any other rule, for a number below 1, and for a day of the month above 31.
