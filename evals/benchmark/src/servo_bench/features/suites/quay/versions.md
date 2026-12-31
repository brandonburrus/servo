# versions

`best(wanted: str, offered: list[str]) -> str | None`

The highest of the offered versions that somebody can use, as it was offered.

A version is `1.4.2`, perhaps with a preview such as `-beta.2` after it, and then perhaps a build such as `+linux`. All three numbers are there. One that ends in `!` was withdrawn.

- The numbers count from left to right, as numbers. A preview is lower than its version without one. Two previews are compared part by part, where parts are separated by dots: numbers as numbers, texts by their characters, and a number is lower than a text. When one preview is the beginning of the other, the shorter one is lower. The build does not count. Of versions that are equal but for the build, the one offered last is taken.

What is wanted is one or more conditions with spaces between them, which all have to hold. `||` separates groups of which one has to hold.

- `1.4.2` is exactly this version, whatever its build. `1.4` and `1` are any version that begins so, and so is `1.4.x`. `*` is any version.
- `>1.4.2`, `>=1.4`, `<2`, `<=1.4.2`. Numbers that are left out are 0 here, also in `<=1.4`.
- `~1.4.2` is at least this and still 1.4. `~1.4` is the same as `~1.4.0`, and `~1` is any 1.
- `^1.4.2` is at least this and the first number that is not 0 stays: `^0.4.2` is still 0.4, and `^0.0.3` is 0.0.3 alone. Numbers that are left out are 0 but do not hold anything: `^0.4` is any 0.4, and `^0` any 0.
- A preview is taken only when a condition of the group that lets it in names a preview of the same three numbers. `>=1.4.0-beta.1` lets in `1.4.0-beta.2`, and not `1.5.0-beta.1`.
- A withdrawn version is taken only when a condition of the group that lets it in is exactly this version, without an operator. The `!` is no part of what is wanted, and is there in the result.
- `ValueError` for conditions that do not read so, also when no version is offered.
