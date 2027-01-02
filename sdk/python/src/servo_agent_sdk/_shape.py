"""What fits a type of Python: its JSON Schema, and the value of that type that some JSON is."""

from __future__ import annotations

import dataclasses
import enum
import itertools
import json
import sys
import types
import typing
from collections.abc import Callable, Mapping
from typing import Any, Literal, Union

from ._errors import InvalidAgentError, Misfit, message_of
from ._json_schema import is_same

Read = Callable[[Any], Any]


class DoesNotFit(ValueError):
    """Some JSON is not of the type that it is read as."""

    def __init__(self, *errors: Misfit) -> None:
        super().__init__(*errors)
        self.errors = errors

    def below(self, name: object) -> DoesNotFit:
        """The same, for what has this at `name`."""
        return DoesNotFit(
            *(Misfit(f"{name}.{path}" if path else str(name), why) for path, why in self.errors)
        )


class Unknown(TypeError):
    """There is no schema for a type."""


@dataclasses.dataclass(frozen=True)
class Shape:
    schema: dict[str, Any]
    read: Read


_PLAIN = {str: "string", int: "integer", float: "number", bool: "boolean"}


def shape_of(hint: Any, what: str) -> Shape:
    """What fits `hint`, where `what` has that type."""
    shapes = Shapes()
    try:
        schema, read = shapes.of(hint)
    except Unknown as error:
        raise InvalidAgentError(f"{what}: {error}") from None
    return Shape(shapes.whole(schema), read)


class Shapes:
    """The shapes of types that go into one schema."""

    def __init__(self) -> None:
        self._defs: dict[str, Any] = {}
        # Those that are being looked at, to see one that has itself in it.
        self._within: list[type] = []

    def whole(self, schema: dict[str, Any]) -> dict[str, Any]:
        return {**schema, "$defs": self._defs} if self._defs else schema

    def of(self, hint: Any) -> tuple[dict[str, Any], Read]:
        if hint is Any:
            return {}, lambda value: value
        if hint is None or hint is type(None):
            return {"type": "null"}, _nothing
        if isinstance(hint, type) and hint in _PLAIN:
            return {"type": _PLAIN[hint]}, _plain(hint)
        if _is_of_pydantic(hint):
            return self._of_pydantic(hint)
        of, inside = typing.get_origin(hint), typing.get_args(hint)
        if hasattr(hint, "__metadata__"):
            schema, read = self.of(inside[0])
            return _described(schema, hint), read
        if of is Literal:
            return _choice([(one, one) for one in inside])
        if of is Union or (sys.version_info >= (3, 10) and of is types.UnionType):
            return self._union(inside)
        if hint is list or of is list:
            return self._list(inside[0] if inside else Any)
        if hint is dict or of is dict:
            if inside and inside[0] not in (str, Any):
                raise Unknown(f"the keys of an object are text in JSON, and not {inside[0]!r}")
            return self._dict(inside[1] if inside else Any)
        if isinstance(hint, type):
            if issubclass(hint, enum.Enum):
                return _choice([(one.value, one) for one in hint])
            if dataclasses.is_dataclass(hint) or hasattr(hint, "__required_keys__"):
                return self._fields(hint)
        raise Unknown(
            f"no schema follows from the type {hint!r}. Use types of JSON, dataclasses, "
            "TypedDicts, enums, or models of Pydantic"
        )

    def _union(self, inside: tuple[Any, ...]) -> tuple[dict[str, Any], Read]:
        made = [self.of(one) for one in inside]

        def read(value: Any) -> Any:
            errors: list[Misfit] = []
            # `3` is an `int` before it is a `float`.
            reads = [read for _, read in made]
            exact = [reads[at] for at, hint in enumerate(inside) if hint is type(value)]
            for one in exact + reads:
                try:
                    return one(value)
                except DoesNotFit as error:
                    errors.extend(error.errors)
            raise DoesNotFit(*errors)

        return {"anyOf": [schema for schema, _ in made]}, read

    def _list(self, item: Any) -> tuple[dict[str, Any], Read]:
        schema, one = self.of(item)

        def read(value: Any) -> Any:
            if not isinstance(value, list):
                raise DoesNotFit(Misfit("", "it is no list"))
            return [_below(at, one, inner) for at, inner in enumerate(value)]

        return {"type": "array", "items": schema}, read

    def _dict(self, item: Any) -> tuple[dict[str, Any], Read]:
        schema, one = self.of(item)

        def read(value: Any) -> Any:
            if not isinstance(value, dict):
                raise DoesNotFit(Misfit("", "it is no object"))
            return {name: _below(name, one, inner) for name, inner in value.items()}

        return {"type": "object", "additionalProperties": schema}, read

    def _fields(self, kind: type) -> tuple[dict[str, Any], Read]:
        """The fields of a dataclass or a TypedDict."""
        if kind in self._within:
            raise Unknown(f"{kind.__name__} has itself in it, which only a model of Pydantic can")
        self._within.append(kind)
        try:
            hints = typing.get_type_hints(kind, include_extras=True)
        except NameError as error:
            raise Unknown(f"the types of {kind.__name__} are not known: {error}") from None
        if dataclasses.is_dataclass(kind):
            required = {
                one.name: one.default is one.default_factory is dataclasses.MISSING
                for one in dataclasses.fields(kind)
                if one.init
            }
        else:
            usual = kind.__required_keys__  # type: ignore[attr-defined]
            required = {name: name in usual for name in hints}
        properties, reads = {}, {}
        for name in required:
            hint = hints[name]
            # Each of these is there only where the class does not say it for all.
            marker = getattr(typing.get_origin(hint), "_name", None)
            if marker in ("Required", "NotRequired", "ReadOnly"):
                hint = typing.get_args(hint)[0]
                if marker != "ReadOnly":
                    required[name] = marker == "Required"
            properties[name], reads[name] = self.of(hint)
        self._within.pop()

        def read(value: Any) -> Any:
            if not isinstance(value, dict):
                raise DoesNotFit(Misfit("", "it is no object"))
            # Which of several it is can be seen by that.
            other = [name for name in value if name not in required]
            if other:
                raise DoesNotFit(*(Misfit(name, "there is no such field") for name in other))
            missing = [name for name, needs in required.items() if needs and name not in value]
            if missing:
                raise DoesNotFit(*(Misfit(name, "it is missing") for name in missing))
            # In their order, so that the first that is wrong is the one that is told.
            given = {
                name: _below(name, one, value[name]) for name, one in reads.items() if name in value
            }
            try:
                return kind(**given)
            except DoesNotFit:
                raise
            except (TypeError, ValueError) as error:
                # What a dataclass checks by itself.
                raise DoesNotFit(Misfit("", message_of(error))) from error

        needed = [name for name, needs in required.items() if needs]
        return {**object_of(properties, needed), "additionalProperties": False}, read

    def _of_pydantic(self, hint: Any) -> tuple[dict[str, Any], Read]:
        from pydantic import TypeAdapter, ValidationError
        from pydantic.errors import PydanticUndefinedAnnotation, PydanticUserError

        try:
            adapter = TypeAdapter(hint)
            schema = adapter.json_schema()
        except (PydanticUndefinedAnnotation, PydanticUserError) as error:
            raise Unknown(message_of(error).splitlines()[0]) from None

        def read(value: Any) -> Any:
            try:
                # As JSON, where a strict model takes a date as text.
                return adapter.validate_json(json.dumps(value))
            except ValidationError as error:
                raise DoesNotFit(
                    *(
                        Misfit(".".join(map(str, one["loc"])), one["msg"])
                        for one in error.errors(include_url=False, include_input=False)
                    )
                ) from None

        return _described(self._adopted(schema), hint), read

    def _adopted(self, schema: dict[str, Any]) -> dict[str, Any]:
        """`schema` with its definitions among those of the whole, where two can have one name."""
        defs = schema.pop("$defs", {})
        names: dict[str, str] = {}

        def renamed(node: Any) -> Any:
            if isinstance(node, list):
                return [renamed(one) for one in node]
            if not isinstance(node, dict):
                return node
            return {
                key: names.get(value, value)
                if key == "$ref" and isinstance(value, str)
                else renamed(value)
                for key, value in node.items()
            }

        # Either all of them have their names or none, since they refer to each other.
        for at in itertools.count(1):
            names = {f"#/$defs/{name}": f"#/$defs/{name}{at if at > 1 else ''}" for name in defs}
            made = {names[f"#/$defs/{name}"][8:]: renamed(one) for name, one in defs.items()}
            if len(made) == len(defs) and all(
                self._defs.get(name, one) == one for name, one in made.items()
            ):
                break
        self._defs.update(made)
        whole: dict[str, Any] = renamed(schema)
        return whole


def _described(schema: dict[str, Any], hint: Any) -> dict[str, Any]:
    """`schema` with what an `Annotated` type says in words."""
    said = next((one for one in getattr(hint, "__metadata__", ()) if isinstance(one, str)), None)
    return schema if said is None else {**schema, "description": said}


def object_of(properties: Mapping[str, Any], required: list[str]) -> dict[str, Any]:
    made: dict[str, Any] = {"type": "object", "properties": dict(properties)}
    if required:
        made["required"] = required
    return made


def _below(name: object, read: Read, value: Any) -> Any:
    try:
        return read(value)
    except DoesNotFit as error:
        raise error.below(name) from error.__cause__


def _nothing(value: Any) -> None:
    if value is not None:
        raise DoesNotFit(Misfit("", "it is not null"))


def _plain(kind: type) -> Read:
    def read(value: Any) -> Any:
        if isinstance(value, bool) == (kind is bool):
            if isinstance(value, kind):
                return value
            # JSON has one kind of number.
            if kind is float and isinstance(value, int):
                return float(value)
            if kind is int and isinstance(value, float) and value.is_integer():
                return int(value)
        raise DoesNotFit(Misfit("", f"it is no {_PLAIN[kind]}"))

    return read


def _choice(choices: list[tuple[Any, Any]]) -> tuple[dict[str, Any], Read]:
    """One of several values, each with what it is read as."""
    values = [value for value, _ in choices]
    if not all(one is None or type(one) in _PLAIN for one in values):
        raise Unknown(f"these choices are not all in JSON: {values}")
    schema: dict[str, Any] = {"enum": values}
    kinds = {type(one) for one in values}
    if len(kinds) == 1 and type(None) not in kinds:
        schema["type"] = _PLAIN[kinds.pop()]

    def read(value: Any) -> Any:
        for one, made in choices:
            if is_same(one, value):
                return made
        raise DoesNotFit(Misfit("", f"it is none of {', '.join(map(repr, values))}"))

    return schema, read


def _is_of_pydantic(hint: Any) -> bool:
    """Whether only Pydantic knows what `hint` is: a model, or a type with a rule of its `Field`."""
    if "pydantic" not in sys.modules:
        return False
    if isinstance(hint, type) and not typing.get_args(hint):
        return hasattr(hint, "__pydantic_validator__") or hasattr(
            hint, "__get_pydantic_core_schema__"
        )
    if typing.get_origin(hint) is not None and hasattr(hint, "__pydantic_validator__"):
        return True
    return any(
        type(one).__module__.partition(".")[0] in ("pydantic", "annotated_types")
        for one in getattr(hint, "__metadata__", ())
    )
