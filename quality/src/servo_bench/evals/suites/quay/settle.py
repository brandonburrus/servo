from datetime import timedelta
from typing import Any


def settle(invoices: list[dict[str, Any]], payments: list[dict[str, Any]]) -> dict[str, Any]:
    known: dict[str, dict[str, Any]] = {}
    left: dict[str, int] = {}
    credit: dict[str, int] = {}
    late: set[str] = set()
    events = [(invoice["issued"], 0, invoice["id"], invoice) for invoice in invoices]
    events += [(payment["day"], 1, payment["id"], payment) for payment in payments]
    for day, is_payment, name, event in sorted(events, key=lambda event: event[:3]):
        customer = event["customer"]
        if not is_payment:
            used = min(credit.get(customer, 0), event["cents"])
            credit[customer] = credit.get(customer, 0) - used
            known[name] = event
            left[name] = event["cents"] - used
            continue
        own = [i for i, invoice in known.items() if invoice["customer"] == customer and left[i]]
        own.sort(key=lambda i: (known[i]["due"], i))
        for i in own:
            if i not in late and left[i] >= 1000 and day > known[i]["due"] + timedelta(days=14):
                late.add(i)
                left[i] += 500
        if event.get("for") in own:
            own.remove(event["for"])
            own.insert(0, event["for"])
        cents = event["cents"]
        for i in own:
            paid = min(cents, left[i])
            left[i] -= paid
            cents -= paid
        credit[customer] = credit.get(customer, 0) + cents
    return {
        "open": {i: cents for i, cents in left.items() if cents},
        "credit": {customer: cents for customer, cents in credit.items() if cents},
        "late": sorted(late),
    }
