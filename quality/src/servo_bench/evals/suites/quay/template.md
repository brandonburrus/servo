# template

`render(text: str, values: dict) -> str`

Fills a text in.

- `{name}` is the value of `name`, and `{a.b}` that of `b` in the dict `a`. A name that is not there is the empty text.
- `{{` and `}}` are single braces.
- How a value is written: `True` as `yes`, `False` as `no`, `None` as the empty text, a float that is a whole number without its `.0`, and everything else as `str` gives it.
- Filters follow a bar and are used from left to right, as in `{name|trim|upper}`: `upper`, `lower`, `trim`, `pad 8`, which adds spaces on the right up to that length, and `or some text`, which stands in for a value whose text is empty. The text of `or` goes up to the next bar or the end, without the spaces around it.
- `{#name}...{/name}` is a section. It is left out when the value is not there, `False`, `None`, an empty text, or an empty list or dict. It stays for `0`. For a list it is repeated for each entry, and for everything else it is there once.
- `{^name}...{/name}` is there exactly when the section `{#name}` would be left out.
- Inside a section, `{.}` is the entry. When the entry of a list, or the value itself, is a dict, a name is first looked up there and then further out. For `{a.b}` only `a` is looked up so: where the nearest `a` has no `b`, there is no value.
- When a line holds nothing but the opening or closing tag of a section and spaces, the whole line is left out, with its line break.
- What a value says is never filled in again.
- `ValueError` for a section that is not closed or closed by another name, for a filter that is not there, and for a single brace that is no tag.
