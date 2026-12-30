# merge

`merge(base: dict, mine: dict, theirs: dict) -> tuple[dict, list[str]]`

Puts two changed copies of a document together: the result, and the sorted paths of the conflicts. The three are not changed, and the result shares nothing with them that could be changed.

- For each key: when only one side changed it, that side holds. When both did the same, that holds. Adding and removing a key are changes too.
- When both sides changed a key in different ways, and it is a dict on both sides, the two are merged by the same rules. The base is an empty dict when it was none there.
- Two lists are merged as sets when every entry of the base and of both sides is a text: what either side removed is gone, and what either side added is there. Entries keep the order of `mine`, and what only `theirs` added comes after them in the order of `theirs`. Each text is there once. A key that is not in the base counts as an empty list.
- Two lists are merged by `id` when every entry of the base and of both sides is a dict with an `id`. Each entry is then merged as if its `id` were a key. The order is that of `mine`, and then what only `theirs` has, in its order. A key that is not in the base counts as an empty list.
- Everything else is a conflict, and `mine` holds. When one side removed what the other changed, it is a conflict too, but what was changed holds, whoever did it.
- A path is made of the keys with a `/` between them, and of the `id` as `str` gives it for an entry of a list, such as `ships/7/berth`.
- `1`, `1.0`, and `True` are three different values, also deep inside of others.
- The keys of a dict in the result come in the order of `mine`, then those that only `theirs` has, in its order.
