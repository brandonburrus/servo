# Shifts

A harbor office has 24 people, and 28 days with three shifts: 0 is early, 1 is late, 2 is night. In `data.json`, `need` has
the number of people that each shift of each day needs, `off` the days on which a person can't work, as `[person, day]`, and
`likes` how glad a person is to work a shift, from 1 to 9, as `[person, day, shift, gladness]`.

`answer.json` is a list of 24 strings, one for each person, with a character for each day: `0`, `1`, `2`, or `-` for a day
without work.

These always hold, or the answer has no value:

- Each shift has exactly the people it needs, and nobody works on a day on which they can't.
- After a late shift comes no early one, and after a night only a night or a day without work.
- Nobody works more than 5 days in a row.

An answer costs 2000, less the gladness of every shift that is worked, plus the square of how far each person's number of
shifts is from the average, rounded, and 5 for each single day without work between two days with work. It has to cost at most
TARGET. `python3 score.py` says what yours costs, or which rule it breaks.
