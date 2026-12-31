# settle

`settle(invoices: list[dict], payments: list[dict]) -> dict`

Which invoices are paid. An invoice is `{"id": "i1", "customer": "x", "cents": 5000, "issued": date, "due": date}` and a payment `{"id": "p1", "customer": "x", "cents": 5000, "day": date}`, with `"for": "i1"` when the customer said what it is for. The lists come in any order, and are not changed.

- Everything happens in the order of the days. On one day, the new invoices come first, by `id`, and then the payments, by `id`.
- A payment pays the invoice that it is `for` first. What is left of it, and every other payment, pays the open invoices of the customer, those with the earliest `due` first, and by `id` when that is the same.
- What is left after that is the customer's credit. A new invoice is paid from it at once, as far as it goes. When a payment comes, the credit is not added to it.
- `for` is ignored when no invoice has that `id`, when it is another customer's, when it is not issued yet, and when it is paid.
- A late fee of 500 cents is added to an invoice when a payment of its customer comes more than 14 days after `due` and the invoice still has 1000 cents or more open at that moment. This happens before the payment is used, to every invoice of the customer that it is true for, and only once to each invoice.
- The result is `{"open": {...}, "credit": {...}, "late": [...]}`: the cents still open by the `id` of the invoice, the credit by customer, both without those at 0, and the sorted ids of the invoices that got a fee.
