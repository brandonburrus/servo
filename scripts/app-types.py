"""Generate the TypeScript types of `servo rpc` from its schema.

Usage: app-types.py [--check]
       app-types.py --samples DIR

An app that isn't written in Rust speaks to Servo through `servo rpc`
(spec/tech/rpc.md). Its types are written by this script from the two schema
snapshots that the SDK's tests hold to the code, so an app that no longer fits
the protocol fails to compile. ``--check`` writes nothing and fails when the
committed types are stale.

``--samples`` writes a value of every type, in each of its forms, for the
compiler to check: with every field, and with only the required ones. The
recorded conversation follows them.

The script refuses a shape it has no rule for. Add the rule here.
"""

from __future__ import annotations

import json
import re
import sys
import textwrap
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCHEMAS = ROOT / "protocol/tests/snapshots/schema"
TYPESCRIPT = ROOT / "app/page/src/servo-protocol.ts"
RECORDED = ROOT / "core/tests/fixtures/app/conversation.jsonl"

NOTICE = "Written by scripts/app-types.py from the schema of `servo rpc`. Do not edit."
# What `servo rpc` does itself, so that no app sends it to a session.
NOT_FOR_APPS = ("hello", "leave", "stop", "piece")
IN_SESSION = "session."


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
    # What no schema says: how blocks are counted, and which characters nobody sees.
    block_places: int
    hidden: list[list[int]]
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


def read_protocol(app: dict, session: dict, facts: dict) -> Protocol:
    protocol = Protocol(app["protocol"], facts["block_places"], facts["hidden_characters"])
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
    return protocol


# Writing.


def pascal(word: str) -> str:
    return "".join(part[:1].upper() + part[1:] for part in re.split(r"[^A-Za-z0-9]+", word))


def comment(text: str, indent: str, mark: str) -> list[str]:
    return [f"{indent}{mark} {line}".rstrip() for line in text.splitlines()]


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
    # A space that breaks no line keeps the two of each together.
    ranges = " ".join(f"[{start:#x},\N{NO-BREAK SPACE}{end:#x}]," for start, end in protocol.hidden)
    wrapped = textwrap.wrap(ranges, 96, initial_indent="  ", subsequent_indent="  ")
    lines += [
        "",
        "/** The blocks an event can have: `seq.place` stands at `seq` times this and `place`. */",
        f"export const BLOCK_PLACES = {protocol.block_places};",
        "",
        "/** The characters that nobody could see, as in Servo's `is_hidden`: from and to. */",
        "export const HIDDEN_CHARACTERS: readonly (readonly [number, number])[] = [",
        *(line.replace("\N{NO-BREAK SPACE}", " ") for line in wrapped),
        "];",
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
            held_type = inner.of if isinstance(inner, Maybe) else inner
            if isinstance(held_type, Ref) and held_type.name in within:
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


def held(value: object, to: str) -> str:
    """A statement that compiles when ``value`` is of the type ``to``.

    Each is one of its own, because TypeScript refuses a list with this many types in it.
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
    lines = ['import type * as Servo from "./servo-protocol";', ""]
    for name in protocol.decls:
        known = samples(protocol, name, True) + samples(protocol, name, False)
        lines += [held(value, f"Servo.{name}") for value in known]
    lines += recorded()
    (to / "samples.ts").write_text("\n".join([*lines, ""]))
    (to / "servo-protocol.ts").write_text(write_typescript(protocol))


def main(arguments: list[str]) -> int:
    names = ("rpc", "connection", "facts")
    schemas = [json.loads((SCHEMAS / f"{name}.json").read_text()) for name in names]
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
    text = write_typescript(protocol)
    if not arguments:
        TYPESCRIPT.write_text(text)
    elif not TYPESCRIPT.exists() or TYPESCRIPT.read_text() != text:
        print(f"{TYPESCRIPT.relative_to(ROOT)} is stale; run `task app:types`", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
