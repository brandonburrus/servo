"""What an answer looks like as JSON Schema: as providers take it, and read back from that."""

from __future__ import annotations

from collections.abc import Callable, Mapping
from typing import Any

Node = dict[str, Any]

# The formats of text that providers know.
_FORMATS = {
    "date-time",
    "time",
    "date",
    "duration",
    "email",
    "hostname",
    "ipv4",
    "ipv6",
    "uuid",
}

# Rules that some providers refuse, and how each is told to the model instead.
_TOLD = {
    "minimum": "at least {}",
    "maximum": "at most {}",
    "exclusiveMinimum": "more than {}",
    "exclusiveMaximum": "less than {}",
    "multipleOf": "a multiple of {}",
    "minLength": "at least {} characters",
    "maxLength": "at most {} characters",
    "pattern": "matching {}",
    "minItems": "at least {} items",
    "maxItems": "at most {} items",
}

_ONE = ("items", "additionalProperties")
_LISTS = ("anyOf", "oneOf", "allOf", "prefixItems")
_NAMED = ("properties", "$defs")

# How deep one schema is written into another. More than any that is not made to be so.
_DEEPEST = 16
# What an object says of its own.
_OF_OBJECTS = ("properties", "required", "type", "additionalProperties", "unevaluatedProperties")


def strict(schema: Mapping[str, Any], root: Mapping[str, Any] | None = None) -> Node:
    """`schema` as providers take it for an answer: every object names each of its properties and
    has no others, and nothing in it is a rule that some of them refuse. A property that can be left
    out can be null instead, which `without_nulls` takes back."""
    root = schema if root is None else root
    node = {key: value for key, value in schema.items() if key not in ("title", "default")}
    if "oneOf" in node:
        node["anyOf"] = node.pop("oneOf")
        # Only some know it, and the choices say it too.
        node.pop("discriminator", None)
    if isinstance(node.get("format"), str) and node["format"] not in _FORMATS:
        del node["format"]
    told = [words.format(node.pop(rule)) for rule, words in _TOLD.items() if rule in node]
    if told:
        about = f"{node['description']} " if node.get("description") else ""
        node["description"] = f"{about}({', '.join(told)})"
    made = _within(node, lambda one: strict(one, root))
    properties = made.get("properties")
    if isinstance(properties, dict):
        required = node.get("required") or []
        for name, one in properties.items():
            if name not in required and not _takes_null(one, root):
                properties[name] = {"anyOf": [one, {"type": "null"}]}
        made["required"] = list(properties)
        made["additionalProperties"] = False
    return made


def _resolved(node: Any, root: Mapping[str, Any]) -> Node | None:
    """The schema that `node` stands for, in `root`."""
    for _ in range(_DEEPEST):
        if not isinstance(node, dict) or not isinstance(node.get("$ref"), str):
            break
        at: Any = root
        for part in node["$ref"].split("/")[1:]:
            part = part.replace("~1", "/").replace("~0", "~")
            at = at.get(part) if isinstance(at, Mapping) else None
        node = at
    return node if isinstance(node, dict) else None


def _takes_null(node: Any, root: Mapping[str, Any]) -> bool:
    schema = _resolved(node, root)
    if schema is None:
        return False
    kind = schema.get("type")
    if kind == "null" or (isinstance(kind, list) and "null" in kind):
        return True
    if ("const" in schema and schema["const"] is None) or None in schema.get("enum", ()):
        return True
    choices = schema.get("anyOf") or schema.get("oneOf") or ()
    return any(_takes_null(one, root) for one in choices)


def without_nulls(value: Any, schema: Any, root: Mapping[str, Any] | None = None) -> Any:
    """`value` without each null that only `strict` allowed, where `schema` is as it was before."""
    root = schema if root is None else root
    choices = _alternatives(schema, root)
    if len(choices) > 1:
        choices = [one for one in choices if _fits(value, one, root)]
    if not choices:
        return value
    node = choices[0]
    if isinstance(value, list):
        return [without_nulls(one, _item_of(node, at), root) for at, one in enumerate(value)]
    if not isinstance(value, dict):
        return value
    properties = node.get("properties") or {}
    return {
        name: without_nulls(one, properties.get(name, node.get("additionalProperties")), root)
        for name, one in value.items()
        if one is not None
        or not _can_be_left_out(node, name)
        or _takes_null(properties[name], root)
    }


def _alternatives(schema: Any, root: Mapping[str, Any], depth: int = 0) -> list[Node]:
    """What `schema` can be, with each choice in a choice on its own."""
    node = _resolved(schema, root)
    if node is None:
        return []
    choices = node.get("anyOf") or node.get("oneOf")
    if not isinstance(choices, list) or depth > _DEEPEST:
        return [node]
    return [inner for one in choices for inner in _alternatives(one, root, depth + 1)]


def _item_of(node: Node, at: int) -> Any:
    first = node.get("prefixItems") or ()
    return first[at] if at < len(first) else node.get("items")


def _can_be_left_out(node: Node, name: str) -> bool:
    return name in (node.get("properties") or {}) and name not in (node.get("required") or ())


def _fits(value: Any, schema: Any, root: Mapping[str, Any]) -> bool:
    """Whether `value`, which fits one of several schemas once they are strict, was written for
    `schema`."""
    if schema is None or isinstance(schema, bool):
        return schema is not False
    return any(_fits_one(value, node, root) for node in _alternatives(schema, root))


def _fits_one(value: Any, node: Node, root: Mapping[str, Any]) -> bool:
    if "const" in node and not is_same(node["const"], value):
        return False
    if "enum" in node and not any(is_same(one, value) for one in node["enum"]):
        return False
    kinds = node.get("type")
    if kinds is not None:
        kinds = kinds if isinstance(kinds, list) else [kinds]
        if not any(_is_of(value, kind) for kind in kinds):
            return False
    if isinstance(value, list):
        return all(_fits(one, _item_of(node, at), root) for at, one in enumerate(value))
    properties = node.get("properties")
    if not isinstance(value, dict) or not isinstance(properties, dict):
        return True
    is_open = isinstance(node.get("additionalProperties"), dict)
    return all(name in value for name in properties) and all(
        is_open
        if name not in properties
        else (one is None and _can_be_left_out(node, name)) or _fits(one, properties[name], root)
        for name, one in value.items()
    )


def is_same(one: Any, other: Any) -> bool:
    """Whether both are the same in JSON, where `1` is not `true`."""
    return one == other and isinstance(one, bool) == isinstance(other, bool)


def _is_of(value: Any, kind: str) -> bool:
    if isinstance(value, bool):
        return kind == "boolean"
    if kind == "integer":
        return isinstance(value, int) or (isinstance(value, float) and value.is_integer())
    kinds: dict[str, Any] = {
        "null": type(None),
        "array": list,
        "object": dict,
        "string": str,
        "number": (int, float),
    }
    return kind in kinds and isinstance(value, kinds[kind])


def plain(schema: Mapping[str, Any], root: Mapping[str, Any] | None = None, depth: int = 0) -> Node:
    """`schema` with every object written out in one place. Where the fields of one object are in
    two schemas, as with `allOf` or with fields beside an `anyOf`, each would forbid those of the
    other once it is `strict`."""
    root = schema if root is None else root
    node = dict(schema)
    if depth > _DEEPEST:
        return node

    if isinstance(node.get("allOf"), list):
        parts = [_resolved(one, root) for one in node["allOf"]]
        made = [plain(one, root, depth + 1) for one in parts if one is not None]
        if len(made) == len(parts) and all("properties" in one for one in made):
            del node["allOf"]
            for one in made:
                node = _both(node, one)
    if depth == 0 and "$ref" in node and "properties" not in node:
        # Providers want to see an object there.
        there = _resolved({"$ref": node["$ref"]}, root)
        if there is not None and "$ref" not in there:
            del node["$ref"]
            node = {**there, **node}
    if "$ref" in node and "properties" in node:
        there = _resolved({"$ref": node.pop("$ref")}, root)
        if there is not None:
            return plain(_both(there, node), root, depth + 1)
    key = next((one for one in ("oneOf", "anyOf") if isinstance(node.get(one), list)), None)
    if key and "properties" in node:
        own = {name: node.pop(name) for name in _OF_OBJECTS if name in node}
        node[key] = [_both(own, _resolved(one, root) or {}) for one in node[key]]
    return _within(node, lambda one: plain(one, root, depth + 1))


def _both(one: Node, other: Node) -> Node:
    """The object that is `one` and `other` at once."""
    made = {**one, **other, "type": "object"}
    made.pop("additionalProperties", None)
    made.pop("unevaluatedProperties", None)
    made["properties"] = {**one.get("properties", {}), **other.get("properties", {})}
    made["required"] = list(dict.fromkeys([*one.get("required", ()), *other.get("required", ())]))
    return made


def _within(node: Node, change: Callable[[Node], Node]) -> Node:
    """`node` with `change` made to each schema in it."""

    def changed(one: Any) -> Any:
        return change(one) if isinstance(one, dict) else one

    made = dict(node)
    for key, value in node.items():
        if key in _ONE:
            made[key] = changed(value)
        elif key in _LISTS and isinstance(value, list):
            made[key] = [changed(one) for one in value]
        elif key in _NAMED and isinstance(value, dict):
            made[key] = {name: changed(one) for name, one in value.items()}
    return made
