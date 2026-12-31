# editor

`class Editor`, made with `Editor(text: str = "")`. A text with a cursor, and undo.

- `text: str`, `cursor: int`, and `selection: tuple[int, int] | None` can be read. The cursor is a place between characters: 0 is before the first one. At the start it is at the end of the text.
- `type(text: str)` puts a text in at the cursor, which is then after it. When something is selected, the text takes its place.
- `backspace()` removes the character before the cursor, and `delete()` the one after it. When something is selected, both remove that and nothing else.
- `move(place: int)` sets the cursor, at the nearest place there is, and ends the selection. `select(start: int, end: int)` selects what is between two places, which can come in any order and are brought to the nearest there are. The cursor is then at `end`. When both are the same, nothing is selected.
- `undo()` and `redo()` give back whether there was something to do. `undo()` takes back one step: the text, the cursor, and the selection are as they were right before the step. `redo()` does it again, and they are as they were right after it.
- One change is one step, with these exceptions. Letters that are typed one at a time right after each other are one step together. A space or line break that is typed belongs to that step too, but the next letter after it begins a new one. Texts of more than one character are always a step of their own. Backspaces right after each other are one step, and so are deletes.
- `move`, `select`, `undo`, `redo`, and `save` always end a step, also when they change nothing. Replacing a selection begins a new step, and letters typed after it belong to that step when it was a single letter.
- A call that changes nothing, such as `backspace()` at the start or `type("")` without a selection, is no step, ends none, and leaves what can be done again.
- A change after `undo()` drops what could be done again.
- `save()` remembers the text as saved. `changed: bool` says whether the text differs from what was last saved, or from the text at the start.
- The 100 latest steps can be undone, and older ones are dropped.
