State = tuple[str, int, tuple[int, int] | None]


class Editor:
    def __init__(self, text: str = "") -> None:
        self.text = text
        self.cursor = len(text)
        self.selection: tuple[int, int] | None = None
        self._saved = text
        self._done: list[tuple[State, State]] = []
        self._undone: list[tuple[State, State]] = []
        # What may still join the last step: "word", "space", "backspace", "delete", or nothing.
        self._open = ""

    @property
    def changed(self) -> bool:
        return self.text != self._saved

    def _state(self) -> State:
        return self.text, self.cursor, self.selection

    def _set(self, state: State) -> None:
        self.text, self.cursor, self.selection = state

    def _change(self, start: int, end: int, text: str, joins: bool, then: str) -> None:
        if start == end and not text:
            return
        before = self._state()
        self.text = self.text[:start] + text + self.text[end:]
        self.cursor = start + len(text)
        self.selection = None
        self._undone.clear()
        if joins:
            before = self._done.pop()[0]
        self._done.append((before, self._state()))
        del self._done[:-100]
        self._open = then

    def type(self, text: str) -> None:
        start, end = self.selection or (self.cursor, self.cursor)
        single = len(text) == 1
        kind = ("space" if text in " \n" else "word") if single else ""
        joins = self.selection is None and single and self._open in ("word", "space")
        if self._open == "space" and kind == "word":
            joins = False
        self._change(start, end, text, joins, kind)

    def _remove(self, start: int, end: int, how: str) -> None:
        if self.selection:
            self._change(*self.selection, "", False, "")
        else:
            self._change(max(0, start), end, "", self._open == how, how)

    def backspace(self) -> None:
        self._remove(self.cursor - 1, self.cursor, "backspace")

    def delete(self) -> None:
        self._remove(self.cursor, min(self.cursor + 1, len(self.text)), "delete")

    def _near(self, place: int) -> int:
        return min(max(place, 0), len(self.text))

    def move(self, place: int) -> None:
        self._open = ""
        self.cursor = self._near(place)
        self.selection = None

    def select(self, start: int, end: int) -> None:
        self._open = ""
        start, end = self._near(start), self._near(end)
        self.cursor = end
        self.selection = (min(start, end), max(start, end)) if start != end else None

    def undo(self) -> bool:
        self._open = ""
        if not self._done:
            return False
        step = self._done.pop()
        self._undone.append(step)
        self._set(step[0])
        return True

    def redo(self) -> bool:
        self._open = ""
        if not self._undone:
            return False
        step = self._undone.pop()
        self._done.append(step)
        self._set(step[1])
        return True

    def save(self) -> None:
        self._open = ""
        self._saved = self.text
