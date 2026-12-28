"""Generate the Swift and TypeScript types of `servo rpc` from its schema.

Usage: app-types.py [--check]
       app-types.py --samples DIR

An app that isn't written in Rust speaks to Servo through `servo rpc`
(spec/tech/rpc.md). Its types are written by this script from the two schema
snapshots that the SDK's tests hold to the code, so an app that no longer fits
the protocol fails to compile. ``--check`` writes nothing and fails when the
committed types are stale.

``--samples`` writes a value of every type, in each of its forms, for the tests
of both languages: with every field, with only the required ones, and with what
a newer Servo could add. The recorded conversation follows them for TypeScript;
the Swift tests read it themselves.

The script refuses a shape it has no rule for. Add the rule here, with both
languages in mind.
"""

from __future__ import annotations

import json
import re
import sys
import textwrap
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCHEMAS = ROOT / "sdk/tests/snapshots/schema"
SWIFT = ROOT / "clients/swift/Sources/ServoProtocol/Generated.swift"
SWIFT_NAMES = ROOT / "clients/swift/Tests/ServoProtocolTests/GeneratedNames.swift"
TYPESCRIPT = ROOT / "clients/typescript/servo-protocol.ts"
RECORDED = ROOT / "core/tests/fixtures/app/conversation.jsonl"

NOTICE = "Written by scripts/app-types.py from the schema of `servo rpc`. Do not edit."
# What `servo rpc` does itself, so that no app sends it to a session.
NOT_FOR_APPS = ("hello", "leave", "stop", "piece")
IN_SESSION = "session."
FUTURE = "from_the_future"
SWIFT_WORDS = {
    *("as", "associatedtype", "break", "case", "catch", "class", "continue", "default"),
    *("defer", "do", "else", "enum", "extension", "fallthrough", "false", "for", "func"),
    *("guard", "if", "import", "in", "init", "inout", "internal", "is", "let", "nil"),
    *("operator", "private", "protocol", "public", "repeat", "return", "self", "static"),
    *("struct", "subscript", "super", "switch", "throw", "throws", "true", "try", "var"),
    *("where", "while"),
}


class Unsupported(Exception):
    """A shape that no rule here covers."""


# The types that a field can have.


@dataclass(frozen=True)
class Plain:
    """`string`, `bool`, `int`, `uint64`, `double`, or `json`."""

    name: str


@dataclass(frozen=True)
class Ref:
    name: str


@dataclass(frozen=True)
class Many:
    of: Type
    # For a pair.
    count: int | None = None


@dataclass(frozen=True)
class Lookup:
    of: Type


@dataclass(frozen=True)
class Maybe:
    of: Type


Type = Plain | Ref | Many | Lookup | Maybe


# What a name stands for.


@dataclass(frozen=True)
class Field:
    name: str
    type: Type
    required: bool
    about: str = ""
    # What stands for a field that is left out: `None` when that is for the reader to say.
    default: object = None


@dataclass(frozen=True)
class Variant:
    """One form of a [`Union`]: `tag` says which, as a word beside the fields or as their key."""

    tag: str
    about: str = ""
    # The whole of another type, beside the word.
    whole: str | None = None
    fields: tuple[Field, ...] = ()
    # What is under the key, where the tag is one: another type, or the fields above.
    under: Type | None = None
    fields_under: bool = False


@dataclass(frozen=True)
class Text:
    """A string that is a type of its own, such as an ID."""

    name: str
    about: str


@dataclass(frozen=True)
class Words:
    name: str
    about: str
    words: tuple[tuple[str, str], ...]


@dataclass(frozen=True)
class Struct:
    name: str
    about: str
    fields: tuple[Field, ...]


@dataclass(frozen=True)
class Union:
    name: str
    about: str
    # The field that says which form it is. Without one, a key does, or the whole is a word.
    by: str | None
    variants: tuple[Variant, ...]
    # What every form has.
    fields: tuple[Field, ...] = ()


@dataclass(frozen=True)
class Anything:
    name: str
    about: str


Decl = Text | Words | Struct | Union | Anything


@dataclass(frozen=True)
class Method:
    name: str
    params: str
    reply: str | None
    agent_reply: str | None = None
    for_agent: bool = False


@dataclass
class Protocol:
    number: int
    decls: dict[str, Decl] = field(default_factory=dict)
    app_calls: list[Method] = field(default_factory=list)
    app_tells: list[Method] = field(default_factory=list)
    servo_tells: list[Method] = field(default_factory=list)
    session_calls: list[Method] = field(default_factory=list)
    session_tells: list[Method] = field(default_factory=list)
    session_asks: list[Method] = field(default_factory=list)


# Reading the schema.


def prose(schema: dict | bool) -> str:
    """The description, without the links that only mean something in Rust."""
    text = schema.get("description", "") if isinstance(schema, dict) else ""
    text = re.sub(r"\[(`[^`]+`)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"\[(`[^`]+`)\]", r"\1", text)
    return text.replace("*/", "* /").strip()


def named(ref: str) -> str:
    return ref.removeprefix("#/$defs/")


def read_type(schema: dict | bool, where: str) -> Type:
    if schema is True or not set(schema) - {"description", "default"}:
        return Plain("json")
    if "$ref" in schema:
        return Ref(named(schema["$ref"]))
    if "anyOf" in schema:
        some = [form for form in schema["anyOf"] if form.get("type") != "null"]
        if len(some) == 1 and len(schema["anyOf"]) == 2:
            return Maybe(read_type(some[0], where))
        raise Unsupported(f"{where}: a choice without a name")
    kind = schema.get("type")
    if isinstance(kind, list):
        if len(kind) != 2 or "null" not in kind:
            raise Unsupported(f"{where}: {kind}")
        other = next(name for name in kind if name != "null")
        return Maybe(read_type({**schema, "type": other}, where))
    match kind:
        case "string":
            return Plain("string")
        case "boolean":
            return Plain("bool")
        case "integer":
            return Plain("uint64" if schema.get("format") == "uint64" else "int")
        case "number":
            return Plain("double")
        case "array" if "prefixItems" in schema:
            items = {read_type(item, where) for item in schema["prefixItems"]}
            if len(items) != 1:
                raise Unsupported(f"{where}: a tuple of different types")
            return Many(items.pop(), len(schema["prefixItems"]))
        case "array":
            return Many(read_type(schema["items"], where))
        case "object" if not schema.get("properties"):
            return Lookup(read_type(schema.get("additionalProperties", True), where))
    raise Unsupported(f"{where}: {json.dumps(schema)[:200]}")


def left_out(schema: dict | bool, of: Type) -> object:
    """What a field is when it is left out, for a type that has an obvious nothing."""
    given = schema.get("default") if isinstance(schema, dict) else None
    match of:
        case Plain("bool"):
            return given or False
        case Plain("int" | "uint64" | "double"):
            return given or 0
        case Plain("string"):
            return given or ""
        case Many(count=None) if not given:
            return []
        case Lookup() if not given:
            return {}
        case Ref() if isinstance(given, str):
            return given
    return None


def read_fields(schema: dict, where: str, without: str | None = None) -> tuple[Field, ...]:
    required = schema.get("required", [])
    fields = []
    for name, of in schema.get("properties", {}).items():
        if name == without:
            continue
        kind = read_type(of, f"{where}.{name}")
        default = None if name in required else left_out(of, kind)
        fields.append(Field(name, kind, name in required, prose(of), default))
    return tuple(fields)


def the_word(schema: dict) -> str | None:
    """The field with a fixed word, which says what form this is."""
    for name, of in schema.get("properties", {}).items():
        if isinstance(of, dict) and "const" in of:
            return name
    return None


def words_of(schema: dict) -> list[tuple[str, str]] | None:
    about = prose(schema)
    if "const" in schema:
        return [(schema["const"], about)]
    if "enum" in schema:
        return [(word, about) for word in schema["enum"]]
    return None


def read_union(name: str, schema: dict) -> Decl:
    forms = schema.get("oneOf") or schema["anyOf"]
    words = [words_of(form) for form in forms]
    if all(words) and "properties" not in schema:
        return Words(name, prose(schema), tuple(word for some in words for word in some))

    by = {the_word(form) for form in forms}
    shared = read_fields(schema, name)
    variants: list[Variant] = []
    if len(by) == 1 and by != {None}:
        tag = by.pop()
        for form in forms:
            word = form["properties"][tag]["const"]
            fields = read_fields(form, f"{name}.{word}", tag)
            whole = named(form["$ref"]) if "$ref" in form else None
            if whole and fields:
                raise Unsupported(f"{name}.{word}: a whole type and more fields")
            variants.append(Variant(word, prose(form), whole, fields))
        return Union(name, prose(schema), tag, tuple(variants), shared)
    for form, some in zip(forms, words, strict=True):
        if some:
            variants += [Variant(word, about) for word, about in some]
            continue
        inside = next(iter(form.get("properties", {}).values()), {})
        if len(form.get("properties", {})) == 1 and inside.get("properties"):
            tag = next(iter(form["properties"]))
            fields = read_fields(inside, f"{name}.{tag}")
            variants.append(Variant(tag, prose(form), fields=fields, fields_under=True))
            continue
        fields = read_fields(form, name)
        if not fields or not all(of.required for of in fields):
            raise Unsupported(f"{name}: a form that no key tells apart")
        about = prose(form)
        if len(fields) == 1:
            variants.append(Variant(fields[0].name, about, under=fields[0].type))
        else:
            variants.append(Variant(fields[0].name, about, fields=fields))
    return Union(name, prose(schema), None, tuple(variants), shared)


def read_decl(name: str, schema: dict | bool) -> Decl:
    if schema is True or not set(schema) - {"description", "default"}:
        return Anything(name, prose(schema))
    if "oneOf" in schema or "anyOf" in schema:
        return read_union(name, schema)
    if words := words_of(schema):
        return Words(name, prose(schema), tuple(words))
    if schema.get("type") == "string":
        return Text(name, prose(schema))
    if schema.get("type") == "object" and "$ref" not in schema:
        return Struct(name, prose(schema), read_fields(schema, name))
    raise Unsupported(f"{name}: {json.dumps(schema)[:200]}")


def names_in(schema: object) -> set[str]:
    return {named(ref) for ref in re.findall(r'"\$ref": "([^"]+)"', json.dumps(schema))}


def read_protocol(app: dict, session: dict) -> Protocol:
    protocol = Protocol(app["protocol"])
    wanted: list[tuple[str, dict]] = [("RpcError", app["$defs"])]

    def method(name: str, of: dict, defs: dict) -> Method:
        for part in ("params", "reply"):
            if part in of:
                wanted.append((named(of[part]["$ref"]), defs))
        agent = of.get("for_agent", {})
        if "reply" in agent:
            wanted.append((named(agent["reply"]["$ref"]), defs))
        return Method(
            name,
            named(of["params"]["$ref"]),
            named(of["reply"]["$ref"]) if "reply" in of else None,
            named(agent["reply"]["$ref"]) if "reply" in agent else None,
            bool(agent),
        )

    for name, of in app["methods"].items():
        if name == f"{IN_SESSION}*":
            continue
        one = method(name, of, app["$defs"])
        if of["from"] == "app":
            (protocol.app_calls if one.reply else protocol.app_tells).append(one)
        elif of["from"] == "servo":
            protocol.servo_tells.append(one)
        else:
            protocol.servo_tells.append(one)
            protocol.app_tells.append(one)
    for name, of in session["methods"].items():
        if name in NOT_FOR_APPS:
            continue
        one = method(name, of, session["$defs"])
        if of["from"] == "client":
            protocol.session_calls.append(one)
        else:
            (protocol.session_asks if one.reply else protocol.session_tells).append(one)

    seen: dict[str, object] = {}
    while wanted:
        name, defs = wanted.pop()
        if name in seen:
            if seen[name] != defs[name]:
                raise Unsupported(f"{name}: an app and a session mean different things by it")
            continue
        seen[name] = defs[name]
        wanted += [(other, defs) for other in names_in(defs[name])]
    protocol.decls = {name: read_decl(name, seen[name]) for name in sorted(seen)}
    for of in protocol.decls.values():
        words = [word for word, _ in of.words] if isinstance(of, Words) else []
        words += [variant.tag for variant in of.variants] if isinstance(of, Union) else []
        if "newer" in words:
            raise Unsupported(f"{of.name}: a word `newer`, which stands for one no app knows")
    return protocol


# Writing.


def pascal(word: str) -> str:
    return "".join(part[:1].upper() + part[1:] for part in re.split(r"[^A-Za-z0-9]+", word))


def camel(word: str) -> str:
    whole = pascal(word)
    return whole[:1].lower() + whole[1:]


def comment(text: str, indent: str, mark: str) -> list[str]:
    return [f"{indent}{mark} {line}".rstrip() for line in text.splitlines()]


def swift_name(word: str) -> str:
    name = camel(word)
    if name[0].isdigit():
        name = f"_{name}"
    return f"`{name}`" if name in SWIFT_WORDS else name


def swift_type(of: Type) -> str:
    match of:
        case Plain(name):
            plain = {"string": "Swift.String", "bool": "Swift.Bool", "int": "Swift.Int"}
            plain |= {"uint64": "Swift.UInt64", "double": "Swift.Double", "json": "JSONValue"}
            return plain[name]
        case Ref(name):
            return f"Servo.{name}"
        case Many(inner):
            return f"[{swift_type(inner)}]"
        case Lookup(inner):
            return f"[Swift.String: {swift_type(inner)}]"
        case Maybe(inner):
            return f"{swift_type(inner)}?"


def swift_literal(value: object, of: Type) -> str:
    if isinstance(of, Ref):
        return f"{swift_type(of)}.{swift_name(str(value))}"
    return "[:]" if value == {} else json.dumps(value)


# A field that can be missing, and one whose absence is a value of its type.
def is_open(of: Field) -> bool:
    return not of.required and of.default is None


def swift_optional(of: Field) -> str:
    kind = swift_type(of.type)
    return f"{kind}?" if is_open(of) and not isinstance(of.type, Maybe) else kind


def swift_fields(fields: tuple[Field, ...], indent: str) -> list[str]:
    lines = []
    for of in fields:
        lines += comment(of.about, indent, "///")
        lines.append(f"{indent}public var {swift_name(of.name)}: {swift_optional(of)}")
    return lines


def swift_init(fields: list[tuple[str, str, str | None]], indent: str) -> list[str]:
    """An initializer from the name, type, and default of each field."""
    if not fields:
        return [f"{indent}public init() {{}}"]
    lines = [f"{indent}public init("]
    for at, (name, kind, default) in enumerate(fields):
        end = "," if at + 1 < len(fields) else ""
        given = f" = {default}" if default is not None else ""
        lines.append(f"{indent}    {name}: {kind}{given}{end}")
    lines.append(f"{indent}) {{")
    lines += [f"{indent}    self.{name.strip('`')} = {name}" for name, _, _ in fields]
    return [*lines, f"{indent}}}"]


def swift_init_fields(fields: tuple[Field, ...]) -> list[tuple[str, str, str | None]]:
    out = []
    for of in fields:
        default = None
        if not of.required:
            default = "nil" if of.default is None else swift_literal(of.default, of.type)
        out.append((swift_name(of.name), swift_optional(of), default))
    return out


def swift_keys(names: list[str], indent: str, kind: str = "CodingKeys") -> list[str]:
    if not names:
        return []
    lines = [f"{indent}private enum {kind}: Swift.String, CodingKey {{"]
    for name in names:
        case = swift_name(name)
        same = case.strip("`") == name
        lines.append(f"{indent}    case {case}" + ("" if same else f" = {json.dumps(name)}"))
    return [*lines, f"{indent}}}"]


def swift_decode(fields: tuple[Field, ...], indent: str, box: str = "box") -> list[str]:
    lines = []
    for of in fields:
        name = swift_name(of.name)
        kind = swift_type(of.type.of if isinstance(of.type, Maybe) else of.type)
        ask = "decode" if of.required and not isinstance(of.type, Maybe) else "decodeIfPresent"
        line = f"{indent}{name} = try {box}.{ask}({kind}.self, forKey: .{name})"
        if of.default is not None:
            line += f" ?? {swift_literal(of.default, of.type)}"
        lines.append(line)
    return lines


def swift_encode(fields: tuple[Field, ...], indent: str, box: str = "box") -> list[str]:
    lines = []
    for of in fields:
        name = swift_name(of.name)
        if of.required or of.default is not None:
            line = f"try {box}.encode({name}, forKey: .{name})"
            if of.default is not None:
                line = f"if {name} != {swift_literal(of.default, of.type)} {{ {line} }}"
        else:
            line = f"try {box}.encodeIfPresent({name}, forKey: .{name})"
        lines.append(indent + line)
    return lines


CODABLE = "Codable, Hashable, Sendable"


def swift_struct(name: str, about: str, fields: tuple[Field, ...], indent: str) -> list[str]:
    inner = indent + "    "
    lines = [*comment(about, indent, "///"), f"{indent}public struct {name}: {CODABLE} {{"]
    lines += swift_fields(fields, inner)
    lines += ["", *swift_init(swift_init_fields(fields), inner)]
    if fields:
        lines += ["", *swift_keys([of.name for of in fields], inner)]
    # Swift writes the rest itself, except what a field that is left out stands for, and the
    # `null` that has to be sent.
    if any(of.default is not None or (of.required and isinstance(of.type, Maybe)) for of in fields):
        lines += ["", f"{inner}public init(from decoder: any Decoder) throws {{"]
        lines.append(f"{inner}    let box = try decoder.container(keyedBy: CodingKeys.self)")
        lines += swift_decode(fields, inner + "    ")
        lines += [f"{inner}}}", "", f"{inner}public func encode(to encoder: any Encoder) throws {{"]
        lines.append(f"{inner}    var box = encoder.container(keyedBy: CodingKeys.self)")
        lines += swift_encode(fields, inner + "    ")
        lines.append(f"{inner}}}")
    return [*lines, f"{indent}}}"]


def swift_words(of: Words, indent: str) -> list[str]:
    inner = indent + "    "
    lines = [*comment(of.about, indent, "///")]
    lines.append(f"{indent}public enum {of.name}: RawRepresentable, {CODABLE} {{")
    for word, about in of.words:
        lines += [*comment(about, inner, "///"), f"{inner}case {swift_name(word)}"]
    lines += [f"{inner}/// A word that is newer than this app.", f"{inner}case newer(Swift.String)"]
    lines += [
        "",
        f"{inner}public init(rawValue: Swift.String) {{",
        f"{inner}    switch rawValue {{",
    ]
    for word, _ in of.words:
        lines.append(f"{inner}    case {json.dumps(word)}: self = .{swift_name(word)}")
    lines += [f"{inner}    default: self = .newer(rawValue)", f"{inner}    }}", f"{inner}}}"]
    lines += ["", f"{inner}public var rawValue: Swift.String {{", f"{inner}    switch self {{"]
    for word, _ in of.words:
        lines.append(f"{inner}    case .{swift_name(word)}: {json.dumps(word)}")
    lines += [f"{inner}    case .newer(let word): word", f"{inner}    }}", f"{inner}}}"]
    return [*lines, f"{indent}}}"]


def variant_payload(variant: Variant) -> str | None:
    """The Swift type of what a form carries, as seen from inside its union."""
    if variant.whole:
        return f"Servo.{variant.whole}"
    if variant.under:
        return swift_type(variant.under)
    return pascal(variant.tag) if variant.fields else None


def swift_forms(of: Union, name: str, about: str, indent: str) -> list[str]:
    """The enum with the forms of a union."""
    inner = indent + "    "
    deep = inner + "    "
    lines = [*comment(about, indent, "///"), f"{indent}public enum {name}: {CODABLE} {{"]
    for variant in of.variants:
        payload = variant_payload(variant)
        lines += comment(variant.about, inner, "///")
        lines.append(f"{inner}case {swift_name(variant.tag)}" + (f"({payload})" if payload else ""))
    lines += [f"{inner}/// A form that is newer than this app, as it was sent."]
    lines.append(f"{inner}case newer(JSONValue)")
    for variant in of.variants:
        if variant.fields:
            lines += ["", *swift_struct(pascal(variant.tag), variant.about, variant.fields, inner)]

    keyed = [variant for variant in of.variants if variant.under or (not of.by and variant.fields)]
    keys = [of.by] if of.by else [variant.tag for variant in keyed]
    lines += ["", *swift_keys(keys, inner)]
    lines += ["", f"{inner}public init(from decoder: any Decoder) throws {{"]
    if of.by:
        by = swift_name(of.by)
        lines.append(f"{deep}let box = try decoder.container(keyedBy: CodingKeys.self)")
        lines.append(f"{deep}switch try box.decode(Swift.String.self, forKey: .{by}) {{")
        for variant in of.variants:
            payload = variant_payload(variant)
            made = f"(try {payload}(from: decoder))" if payload else ""
            lines.append(
                f"{deep}case {json.dumps(variant.tag)}: self = .{swift_name(variant.tag)}{made}"
            )
        lines += [f"{deep}default: self = .newer(try JSONValue(from: decoder))", f"{deep}}}"]
    else:
        plain = [variant for variant in of.variants if variant not in keyed]
        if plain:
            lines += [
                f"{deep}let whole = try decoder.singleValueContainer()",
                f"{deep}if let word = try? whole.decode(Swift.String.self) {{",
            ]
            lines.append(f"{deep}    switch word {{")
            for variant in plain:
                lines.append(
                    f"{deep}    case {json.dumps(variant.tag)}: self = .{swift_name(variant.tag)}"
                )
            lines += [f"{deep}    default: self = .newer(.string(word))", f"{deep}    }}"]
            lines += [f"{deep}    return", f"{deep}}}"]
        lines.append(f"{deep}let box = try decoder.container(keyedBy: CodingKeys.self)")
        for at, variant in enumerate(keyed):
            case = swift_name(variant.tag)
            lead = "if" if at == 0 else "} else if"
            lines.append(f"{deep}{lead} box.contains(.{case}) {{")
            if isinstance(variant.under, Maybe):
                made = (
                    f"try box.decodeIfPresent({swift_type(variant.under.of)}.self, forKey: .{case})"
                )
            elif variant.under or variant.fields_under:
                kind = variant_payload(variant)
                made = f"try box.decode({kind}.self, forKey: .{case})"
            else:
                made = f"try {pascal(variant.tag)}(from: decoder)"
            lines.append(f"{deep}    self = .{case}({made})")
        lines += [
            f"{deep}}} else {{",
            f"{deep}    self = .newer(try JSONValue(from: decoder))",
            f"{deep}}}",
        ]
    lines += [f"{inner}}}", "", f"{inner}public func encode(to encoder: any Encoder) throws {{"]
    lines.append(f"{deep}switch self {{")
    for variant in of.variants:
        case = swift_name(variant.tag)
        payload = variant_payload(variant)
        lines.append(f"{deep}case .{case}" + ("(let it)" if payload else "") + ":")
        box = f"{deep}    var box = encoder.container(keyedBy: CodingKeys.self)"
        if of.by:
            lines += [box, f"{deep}    try box.encode({json.dumps(variant.tag)}, forKey: .{by})"]
            if payload:
                lines.append(f"{deep}    try it.encode(to: encoder)")
        elif variant.under or variant.fields_under:
            lines += [box, f"{deep}    try box.encode(it, forKey: .{case})"]
        elif payload:
            lines.append(f"{deep}    try it.encode(to: encoder)")
        else:
            lines.append(f"{deep}    var box = encoder.singleValueContainer()")
            lines.append(f"{deep}    try box.encode({json.dumps(variant.tag)})")
    lines += [f"{deep}case .newer(let it):", f"{deep}    try it.encode(to: encoder)"]
    return [*lines, f"{deep}}}", f"{inner}}}", f"{indent}}}"]


def swift_union(of: Union, indent: str) -> list[str]:
    if not of.fields:
        return swift_forms(of, of.name, of.about, indent)
    if any(shared.name == "content" for shared in of.fields):
        raise Unsupported(f"{of.name}: a field called `content`, which holds the form")
    inner = indent + "    "
    lines = [*comment(of.about, indent, "///"), f"{indent}public struct {of.name}: {CODABLE} {{"]
    lines += swift_fields(of.fields, inner)
    lines += [
        f"{inner}/// What it is, with what only that has.",
        f"{inner}public var content: Content",
        "",
    ]
    lines += swift_forms(of, "Content", "", inner)
    given = [*swift_init_fields(of.fields), ("content", "Content", None)]
    lines += ["", *swift_init(given, inner), ""]
    lines += swift_keys([shared.name for shared in of.fields], inner)
    lines += ["", f"{inner}public init(from decoder: any Decoder) throws {{"]
    lines.append(f"{inner}    let box = try decoder.container(keyedBy: CodingKeys.self)")
    lines += swift_decode(of.fields, inner + "    ")
    lines += [f"{inner}    content = try Content(from: decoder)", f"{inner}}}"]
    lines += ["", f"{inner}public func encode(to encoder: any Encoder) throws {{"]
    lines.append(f"{inner}    try content.encode(to: encoder)")
    lines.append(f"{inner}    var box = encoder.container(keyedBy: CodingKeys.self)")
    lines += [*swift_encode(of.fields, inner + "    "), f"{inner}}}"]
    return [*lines, f"{indent}}}"]


def swift_decl(of: Decl) -> list[str]:
    match of:
        case Words():
            return swift_words(of, "    ")
        case Struct(name, about, fields):
            return swift_struct(name, about, fields, "    ")
        case Union():
            return swift_union(of, "    ")
        case Anything(name, about):
            return [*comment(about, "    ", "///"), f"    public typealias {name} = JSONValue"]
        case Text(name, about):
            return [
                *comment(about, "    ", "///"),
                f"    public struct {name}: RawRepresentable, {CODABLE} {{",
                "        public var rawValue: Swift.String",
                "",
                "        public init(rawValue: Swift.String) {",
                "            self.rawValue = rawValue",
                "        }",
                "    }",
            ]


def swift_messages(name: str, about: str, methods: list[Method], session: str | None) -> list[str]:
    """An enum of messages that Servo sends, which is read by the name of the method."""
    lines = [*comment(about, "    ", "///"), f"    public enum {name}: Hashable, Sendable {{"]
    for one in methods:
        lines.append(f"        case {camel(one.name)}(Servo.{one.params})")
        if one.for_agent:
            lines.append("        /// The same about one of the session's agents.")
            lines.append(f"        case agent{pascal(one.name)}(ForAgent<Servo.{one.params}>)")
    if session:
        lines.append("        /// Something that a session says.")
        lines.append(f"        case session(handle: Swift.String, {session})")
    lines.append("        /// A message that is newer than this app.")
    lines.append("        case newer(method: Swift.String, JSONValue)")
    lines += ["", "        init(method: Swift.String, from params: any Decoder) throws {"]
    lines.append("            switch method {")
    for one in methods:
        made = f"self = .{camel(one.name)}(try Servo.{one.params}(from: params))"
        if one.for_agent:
            lines += [
                f"            case {json.dumps(one.name)} where try AboutAgent.isSo(params):",
                f"                self = .agent{pascal(one.name)}(try ForAgent(from: params))",
            ]
        lines.append(f"            case {json.dumps(one.name)}: {made}")
    if session:
        lines += [
            "            case _ where method.hasPrefix(Servo.inSession):",
            f"                let said = try InSession<{session}>(method: method, from: params)",
            "                self = .session(handle: said.handle, said.message)",
        ]
    lines.append("            default: self = .newer(method: method, try JSONValue(from: params))")
    return [*lines, "            }", "        }", "    }"]


def write_swift(protocol: Protocol) -> str:
    lines = [f"// {NOTICE}", "", "// swift-format-ignore-file", "", "extension Servo {"]
    lines += ["    /// The version of the protocol, which an app names in `hello`."]
    lines += [f"    public static let protocolVersion = {protocol.number}"]
    for of in protocol.decls.values():
        lines += ["", *swift_decl(of)]
    told = "What a session tells an app, without waiting for an answer."
    asked = "What a session asks an app. It waits for the answer."
    lines += ["", *swift_messages("SessionNotification", told, protocol.session_tells, None)]
    lines += ["", *swift_messages("SessionQuestion", asked, protocol.session_asks, None)]
    told = "What `servo rpc` tells an app."
    lines += [
        "",
        *swift_messages("Notification", told, protocol.servo_tells, "SessionNotification"),
    ]
    lines += ["}", ""]
    for kind, methods in (
        ("ServoCall", protocol.app_calls),
        ("ServoNotice", protocol.app_tells),
        ("SessionCall", protocol.session_calls),
        ("SessionAsk", protocol.session_asks),
    ):
        for one in methods:
            kinds = f"{kind}, AgentCall" if one.agent_reply else kind
            lines.append(f"extension Servo.{one.params}: {kinds} {{")
            lines.append(f"    public static let method = {json.dumps(one.name)}")
            if one.reply:
                lines.append(f"    public typealias Reply = Servo.{one.reply}")
            if one.agent_reply:
                lines.append(f"    public typealias AgentReply = Servo.{one.agent_reply}")
            lines += ["}", ""]
    return "\n".join(lines).rstrip() + "\n"


def write_swift_names(protocol: Protocol) -> str:
    lines = [f"// {NOTICE}", "", "// swift-format-ignore-file", "", "import ServoProtocol", ""]
    lines += [
        "/// Every type, so that a test can read a sample of each.",
        "let everyType: [String: any Codable.Type] = [",
    ]
    lines += [f"    {json.dumps(name)}: Servo.{name}.self," for name in protocol.decls]
    return "\n".join([*lines, "]", ""])


def ts_type(of: Type) -> str:
    match of:
        case Plain(name):
            plain = {"string": "string", "bool": "boolean", "json": "JsonValue"}
            return plain.get(name, "number")
        case Ref(name):
            return name
        case Many(inner, count):
            one = ts_type(inner)
            if count:
                return "[" + ", ".join([one] * count) + "]"
            return f"({one})[]" if " " in one else f"{one}[]"
        case Lookup(inner):
            return f"{{ [key: string]: {ts_type(inner)} }}"
        case Maybe(inner):
            return f"{ts_type(inner)} | null"


def ts_comment(text: str, indent: str) -> list[str]:
    if not text:
        return []
    if "\n" not in text:
        return [f"{indent}/** {text} */"]
    return [f"{indent}/**", *comment(text, indent, " *"), f"{indent} */"]


def ts_fields(fields: tuple[Field, ...], indent: str) -> list[str]:
    lines = []
    for of in fields:
        lines += ts_comment(of.about, indent)
        lines.append(f"{indent}{of.name}{'' if of.required else '?'}: {ts_type(of.type)};")
    return lines


def ts_union(of: Union, taken: set[str]) -> list[str]:
    lines: list[str] = []
    forms = []
    for variant in of.variants:
        if not of.by and not variant.under and not variant.fields:
            forms.append(json.dumps(variant.tag))
            continue
        name = of.name + pascal(variant.tag)
        if name in taken:
            raise Unsupported(f"{name}: a type of its own, and a form of {of.name}")
        taken.add(name)
        forms.append(name)
        base = f" extends {variant.whole}" if variant.whole else ""
        lines += [*ts_comment(variant.about, ""), f"export interface {name}{base} {{"]
        if of.by:
            lines.append(f"  {of.by}: {json.dumps(variant.tag)};")
        if variant.under:
            lines.append(f"  {variant.tag}: {ts_type(variant.under)};")
        if variant.fields_under:
            lines += [f"  {variant.tag}: {{", *ts_fields(variant.fields, "    "), "  };", "}", ""]
        else:
            lines += [*ts_fields(variant.fields, "  "), "}", ""]
    if of.fields:
        lines += [
            f"/** What every form of {of.name} has. */",
            f"export interface {of.name}Common {{",
        ]
        lines += [*ts_fields(of.fields, "  "), "}", ""]
    lines += ts_comment(of.about, "")
    lines.append(f"export type {of.name} =" + (f" {of.name}Common & (" if of.fields else ""))
    lines += [f"  | {form}" for form in forms]
    if of.fields:
        lines.append(");")
    else:
        lines[-1] += ";"
    return lines


def ts_decl(of: Decl, taken: set[str]) -> list[str]:
    match of:
        case Text(name, about):
            return [*ts_comment(about, ""), f"export type {name} = string;"]
        case Anything(name, about):
            return [*ts_comment(about, ""), f"export type {name} = JsonValue;"]
        case Words(name, about, words):
            lines = [*ts_comment(about, ""), f"export type {name} ="]
            for word, said in words:
                lines += [*ts_comment(said, "  "), f"  | {json.dumps(word)}"]
            return [*lines, "  | NewerWord;"]
        case Struct(name, about, fields):
            lines = [*ts_comment(about, ""), f"export interface {name} {{"]
            return [*lines, *ts_fields(fields, "  "), "}"]
        case Union():
            return ts_union(of, taken)


def write_typescript(protocol: Protocol) -> str:
    lines = [f"// {NOTICE}", "//"]
    about = (
        "A newer Servo can say more than these types know: another word where NewerWord is, "
        "another form of a union, another field, and another method. So a `switch` over a form "
        "needs a `default`, which shows a block by its `text` and passes over the rest."
    )
    lines += [f"// {line}" for line in textwrap.wrap(about, 86)]
    lines += ["", "/** The version of the protocol, which an app names in `hello`. */"]
    lines.append(f"export const PROTOCOL = {protocol.number};")
    lines += [
        "",
        "/** A word that is newer than this app: any string, with the known ones still offered. */",
        "export type NewerWord = string & {};",
        "",
        "export type JsonValue =",
        "  | string",
        "  | number",
        "  | boolean",
        "  | null",
        "  | JsonValue[]",
        "  | { [key: string]: JsonValue };",
        "",
        "/** The parameters of every `session.*` message, in both directions. */",
        "export interface InSession<T> {",
        "  /** Which session, as `sessions.open` named it. */",
        "  handle: string;",
        "  params: T;",
        "}",
        "",
        "/** A message about one of a session's agents. */",
        "export type ForAgent<T> = T & { agent: string };",
    ]
    taken = set(protocol.decls)
    for of in protocol.decls.values():
        lines += ["", *ts_decl(of, taken)]

    def table(name: str, about: str, methods: list[Method], agent: bool = False) -> None:
        lines.extend(["", *ts_comment(about, ""), f"export interface {name} {{"])
        for one in methods:
            params = f"ForAgent<{one.params}>" if agent else one.params
            reply = one.agent_reply if agent else one.reply
            value = f"{{ params: {params}; reply: {reply} }}" if reply else params
            lines.append(f"  {json.dumps(one.name)}: {value};")
        lines.append("}")

    agents = [one for one in protocol.session_calls if one.agent_reply]
    about_agents = [one for one in protocol.session_tells if one.for_agent]
    prefix = f"Sent as `{IN_SESSION}<method>` with {{@link InSession}}."
    table("AppCalls", "What an app asks `servo rpc`.", protocol.app_calls)
    table("AppNotifications", "What an app tells `servo rpc`.", protocol.app_tells)
    table("ServoNotifications", "What `servo rpc` tells an app.", protocol.servo_tells)
    table("SessionCalls", f"What an app asks a session. {prefix}", protocol.session_calls)
    table("AgentCalls", f"What an app asks about an agent of a session. {prefix}", agents, True)
    table("SessionNotifications", f"What a session tells an app. {prefix}", protocol.session_tells)
    table(
        "AgentNotifications", f"What a session tells about an agent. {prefix}", about_agents, True
    )
    table("SessionQuestions", f"What a session asks an app. {prefix}", protocol.session_asks)
    return "\n".join(lines) + "\n"


# Samples.


def sample(protocol: Protocol, of: Type, full: bool, within: tuple[str, ...]) -> object:
    match of:
        case Plain(name):
            some = {"string": "text", "bool": True, "int": 7, "uint64": 2**64 - 1, "double": 0.5}
            return some.get(name, {"any": [1, None, "thing"]})
        case Many(inner, count):
            # A type that holds itself ends here.
            if isinstance(inner, Ref) and inner.name in within:
                return []
            return [sample(protocol, inner, full, within)] * (count or 1)
        case Lookup(inner):
            return {"some key": sample(protocol, inner, full, within)}
        case Maybe(inner):
            return sample(protocol, inner, full, within) if full else None
        case Ref(name):
            return next(iter(samples(protocol, name, full, within)))


def sample_fields(
    protocol: Protocol, fields: tuple[Field, ...], full: bool, within: tuple[str, ...]
) -> dict[str, object]:
    out = {}
    for of in fields:
        if full or of.required:
            value = sample(protocol, of.type, full, within)
            if of.type == Plain("bool"):
                value = not of.default
            elif isinstance(of.type, Ref) and value == of.default:
                # Its default can be left out, and is, so that would not show a loss.
                every = samples(protocol, of.type.name, full, within)
                value = next(other for other in every if other != of.default)
            # A list of itself ends as an empty one, which is the same as none.
            if of.required or value != of.default:
                out[of.name] = value
    return out


def samples(
    protocol: Protocol, name: str, full: bool, within: tuple[str, ...] = ()
) -> list[object]:
    """A value of `name` for each of its forms."""
    inside = (*within, name)
    match protocol.decls[name]:
        case Text():
            return ["an-id"]
        case Anything():
            return [{"any": [1, None, "thing"]}]
        case Words(words=words):
            return [word for word, _ in words]
        case Struct(fields=fields):
            return [sample_fields(protocol, fields, full, inside)]
        case Union(by=by, variants=variants, fields=fields):
            shared = sample_fields(protocol, fields, full, inside)
            out: list[object] = []
            for variant in variants:
                made = sample_fields(protocol, variant.fields, full, inside)
                if variant.whole:
                    made |= samples(protocol, variant.whole, full, inside)[0]
                if by:
                    out.append(shared | {by: variant.tag} | made)
                elif variant.under:
                    value = sample(protocol, variant.under, full, inside)
                    out.append(shared | {variant.tag: value})
                elif variant.fields_under:
                    out.append(shared | {variant.tag: made})
                else:
                    out.append(shared | made if made else variant.tag)
            return out


def newer(protocol: Protocol, name: str) -> list[object]:
    """What a newer Servo could send where `name` is."""
    match protocol.decls[name]:
        case Words():
            return [FUTURE]
        case Struct():
            return [{**value, FUTURE: [1]} for value in samples(protocol, name, True)]
        case Union(by=by, fields=fields):
            shared = sample_fields(protocol, fields, False, (name,))
            more = [
                {**v, FUTURE: [1]} for v in samples(protocol, name, True) if isinstance(v, dict)
            ]
            unknown = shared | ({by: FUTURE, "with": {"more": 1}} if by else {FUTURE: 1})
            return [*more, unknown]
    return []


def held(value: object, to: str) -> str:
    """A TypeScript statement that compiles when `value` is a `to`.

    Each is a statement of its own. In one list, the compiler makes a single type of them
    all, and gives up when they are many.
    """
    return f"void ({json.dumps(value)} satisfies {to});"


def recorded() -> list[str]:
    """The recorded conversation as TypeScript, each message held to the type of its method."""
    lines = []
    for line in RECORDED.read_text().splitlines():
        message = json.loads(line)
        if "result" in message:
            lines.append(held(message["result"], "Servo.BlockPage"))
            continue
        method = message["method"].removeprefix(IN_SESSION)
        told = f'Servo.SessionNotifications["{method}"]'
        lines.append(held(message["params"]["params"], told))
    return lines


def write_samples(protocol: Protocol, to: Path) -> None:
    to.mkdir(parents=True, exist_ok=True)
    rows = []
    lines = ['import type * as Servo from "./servo-protocol";', ""]
    for name in protocol.decls:
        known = samples(protocol, name, True) + samples(protocol, name, False)
        rows += [{"type": name, "value": value, "newer": False} for value in known]
        rows += [{"type": name, "value": value, "newer": True} for value in newer(protocol, name)]
        lines += [held(value, f"Servo.{name}") for value in known]
    lines += recorded()
    (to / "samples.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
    (to / "samples.ts").write_text("\n".join([*lines, ""]))
    (to / "servo-protocol.ts").write_text(write_typescript(protocol))


def main(arguments: list[str]) -> int:
    schemas = [json.loads((SCHEMAS / f"{name}.json").read_text()) for name in ("rpc", "connection")]
    protocol = read_protocol(*schemas)
    match arguments:
        case ["--samples", to]:
            write_samples(protocol, Path(to))
            return 0
        case [] | ["--check"]:
            pass
        case _:
            print(__doc__, file=sys.stderr)
            return 2
    writers: dict[Path, Callable[[Protocol], str]] = {
        SWIFT: write_swift,
        SWIFT_NAMES: write_swift_names,
        TYPESCRIPT: write_typescript,
    }
    stale = []
    for path, write in writers.items():
        text = write(protocol)
        if arguments and (not path.exists() or path.read_text() != text):
            stale.append(path)
        elif not arguments:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
    for path in stale:
        print(f"{path.relative_to(ROOT)} is stale; run `task app:types`", file=sys.stderr)
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
