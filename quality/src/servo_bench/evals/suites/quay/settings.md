# settings

`read(text: str) -> dict[str, dict]`

Reads a file of settings: the values of each section, by the name of the section.

- `[harbor]` begins a section, and `key = value` is a value in it. Spaces around names and values do not count. What comes before the first section belongs to the section `""`, which is in the result only when something does. A section without values is there as `{}`.
- `#` begins a comment that goes to the end of the line, at the start of a line or after a space, and not in quotes. Empty lines mean nothing.
- A line that begins with a space or a tab goes on with the value of the line before it, joined by one space. A comment or an empty line between the two changes nothing. When there is no value to go on with in this section, it is a `ValueError`.
- `yes` and `no` are `True` and `False`, in any case. A whole number is an `int`, and one with digits on both sides of a point a `float`, both with a `-` before it or without. Everything else is a text. Nothing after the `=` is `None`.
- A value in double quotes is always a text, with everything in it as it is, and `\"` for a quote in it.
- A value with commas outside of quotes is a list, and each entry is read as a value is. One comma at the end is left out, so `a,` is a list with one entry.
- `key += value` adds to what the key has in this section or in the one it is taken from. What was there and what is added are made lists when they are none, and `None` is an empty list. A key that is not there yet begins as an empty list.
- `[pier : harbor]` takes over all values of `harbor`, which has to come earlier in the file. `harbor` is not changed by it.
- `$name` in a text that is not in quotes is the value of `name` as it is at this line in the same section, or else in the section `""`. When the whole value is `$name`, it keeps its kind, a list too. Otherwise the value is written as in Python's `str`, but `yes`, `no`, and the empty text for `None`. A name is made of letters, digits, and `_`. A name that is not there is a `ValueError`.
- `ValueError` for a section that is there twice, a key that is set twice with `=` in one section (setting one that was taken over is fine), a quote that is not closed, and a line that is none of these.
