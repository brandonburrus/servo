from datetime import date, datetime, time, timedelta


def _night(length_cm: int, day: date) -> int:
    meters = max(6, -(-length_cm // 100))
    cents = meters * (350 if 5 <= day.month <= 9 else 200)
    if day.weekday() in (4, 5):
        cents = (cents * 115 + 50) // 100
    return cents


def fee(length_cm: int, arrive: datetime, leave: datetime, member: bool = False) -> int:
    if leave <= arrive or length_cm <= 0:
        raise ValueError("no such stay")
    day = arrive.date() - timedelta(days=1)
    nights = []
    while datetime.combine(day, time(18)) < leave:
        if datetime.combine(day + timedelta(days=1), time(6)) > arrive:
            nights.append(day)
        day += timedelta(days=1)
    if not nights:
        return _night(length_cm, arrive.date()) // 2
    total = sum(_night(length_cm, night) for at, night in enumerate(nights, 1) if at % 7)
    if member:
        total = total * 90 // 100
    return max(total, 1500)
