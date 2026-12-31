# tariff

`fee(length_cm: int, arrive: datetime, leave: datetime, member: bool = False) -> int`

What a stay at a berth costs, in cents.

- A night begins at 18:00 and ends at 06:00 on the next day. It is the night of the day it begins on. A stay is charged for each night of which it covers any time. A boat that arrives at 06:00 sharp did not stay for the night that ends then, and one that leaves at 18:00 sharp not for the one that begins.
- A night costs 200 cents for each started meter of length, and 350 cents when its day is in May to September. A boat shorter than 6 meters pays for 6.
- The nights of a Friday and of a Saturday cost 15 percent more. The price of such a night is rounded to a whole cent, and half a cent is rounded up.
- Every seventh night of a stay is free: the 7th, the 14th, and so on.
- Members pay 10 percent less for the sum of their nights. The result is rounded down.
- A stay with at least one night costs at least 1500 cents, for members too.
- A stay without a night costs half of what the night of the day of arrival would cost, rounded down. There is no reduction for members on it, and no least amount.
- `ValueError` when the boat does not leave after it arrived, or when its length is not above zero.
