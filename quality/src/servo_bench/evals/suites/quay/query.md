# query

`matches(query: str, record: dict) -> bool`

Whether a record is what somebody searches for.

- `field:value` is true when the field has this value. Case does not matter. A number is compared by its text as `str` gives it, and `True` and `False` are `true` and `false`.
- `field:mar*` is true for every value that begins so. `field:a,b*` is true when either is.
- `field:` with nothing after it is true when the field is missing, `None`, or an empty text or list.
- `field>5`, and `>=`, `<`, `<=`: as numbers when both sides are numbers, and otherwise as texts, without case. A value of the record that is a text is a number when it reads like one.
- `a.b` is the field `b` of the dict in the field `a`.
- A value in double quotes can hold anything. `\"` is a quote in it and `\\` a backslash. In quotes, `*` and `,` mean themselves. In a list, each value has its own quotes: `"a, b",c`.
- When a field is a list, a term is true when it is true for any of its entries. An entry is never looked into further.
- A field that is missing or `None` makes every term with it false, but for `field:` alone.
- A term without a field is a text that is searched for in the values of the record, without case. It is looked for inside of texts, also those in lists directly in the record, and not in numbers, in nested dicts, or in the names of fields. It can be in quotes.
- `and`, `or`, and `not`, in any case, and brackets. `not` binds the closest, then `and`, then `or`. Two terms side by side are joined by `and`. In quotes, these words are texts to search for.
- An empty query is true for every record.
- `ValueError` for everything that does not read so: a bracket or quote that is not closed, `and` with nothing after it, `field>` with no value.
