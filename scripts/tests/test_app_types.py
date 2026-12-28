"""Self-tests for scripts/app-types.py."""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "app-types.py"
spec = importlib.util.spec_from_file_location("app_types", SCRIPT)
assert spec is not None and spec.loader is not None
app_types = importlib.util.module_from_spec(spec)
sys.modules["app_types"] = app_types
spec.loader.exec_module(app_types)

WORD = {"type": "string"}
EMPTY = {"type": "object"}


def ref(name: str) -> dict:
    return {"$ref": f"#/$defs/{name}"}


def app(defs: dict) -> dict:
    """A protocol whose only call takes `Ask`."""
    method = {"from": "app", "params": ref("Ask"), "reply": ref("Done")}
    return {
        "protocol": 1,
        "methods": {"ask": method},
        "$defs": {"RpcError": EMPTY, "Done": EMPTY, "Ask": EMPTY, **defs},
    }


def read(defs: dict, session: dict | None = None) -> object:
    return app_types.read_protocol(app(defs), session or {"methods": {}, "$defs": {}})


class ReadTests(unittest.TestCase):
    def refused(self, why: str, defs: dict, session: dict | None = None) -> None:
        with self.assertRaisesRegex(app_types.Unsupported, why):
            read(defs, session)

    def test_a_shape_without_a_rule_is_refused(self) -> None:
        ask = {"type": "object", "properties": {"it": {"anyOf": [WORD, {"type": "integer"}]}}}
        self.refused("Ask.it: a choice without a name", {"Ask": ask})

    def test_a_form_that_nothing_tells_apart_is_refused(self) -> None:
        form = {"type": "object", "properties": {"it": WORD}}
        self.refused("Ask: a form that no key tells apart", {"Ask": {"oneOf": [form, form]}})

    def test_the_word_that_stands_for_the_unknown_is_refused(self) -> None:
        self.refused("newer", {"Ask": {"type": "string", "enum": ["older", "newer"]}})

    def test_one_name_for_two_things_is_refused(self) -> None:
        method = {"from": "client", "params": ref("Ask"), "reply": ref("Done")}
        session = {"methods": {"send": method}, "$defs": {"Ask": WORD, "Done": EMPTY}}
        self.refused("Ask: an app and a session mean different things", {}, session)

    def test_what_servo_rpc_does_itself_is_left_out(self) -> None:
        method = {"from": "client", "params": ref("Leave"), "reply": ref("Done")}
        session = {"methods": {"leave": method}, "$defs": {"Leave": EMPTY, "Done": EMPTY}}
        protocol = read({}, session)
        self.assertEqual(protocol.session_calls, [])
        self.assertNotIn("Leave", protocol.decls)


class WriteTests(unittest.TestCase):
    def test_a_field_can_be_required_left_out_or_empty(self) -> None:
        fields = {"id": WORD, "note": {"type": ["string", "null"]}, "words": WORD | {"default": ""}}
        ask = {"type": "object", "properties": fields, "required": ["id"]}
        protocol = read({"Ask": ask})
        swift = app_types.write_swift(protocol)
        self.assertIn("public var id: Swift.String\n", swift)
        self.assertIn("public var note: Swift.String?\n", swift)
        self.assertIn('words: Swift.String = ""', swift)
        typescript = app_types.write_typescript(protocol)
        self.assertIn("  id: string;\n  note?: string | null;\n  words?: string;\n", typescript)

    def test_a_null_that_has_to_be_sent_is_written(self) -> None:
        effort = {"type": ["string", "null"]}
        ask = {"type": "object", "properties": {"effort": effort}, "required": ["effort"]}
        swift = app_types.write_swift(read({"Ask": ask}))
        self.assertIn("try box.encode(effort, forKey: .effort)", swift)

    def test_words_that_swift_keeps_for_itself_are_quoted(self) -> None:
        self.assertEqual(app_types.swift_name("default"), "`default`")
        self.assertEqual(app_types.swift_name("5m"), "_5m")
        self.assertEqual(app_types.swift_name("tool.started"), "toolStarted")

    def test_a_link_that_only_rust_knows_is_plain_text(self) -> None:
        said = {"description": "As [`Block`] and [`it`](Self::it) say. [Docs](a.md)"}
        self.assertEqual(app_types.prose(said), "As `Block` and `it` say. [Docs](a.md)")


class SampleTests(unittest.TestCase):
    def test_a_type_that_holds_itself_ends(self) -> None:
        inner = {"type": "array", "items": ref("Ask")}
        ask = {"type": "object", "properties": {"in": inner}, "required": ["in"]}
        self.assertEqual(app_types.samples(read({"Ask": ask}), "Ask", True), [{"in": []}])

    def test_a_field_is_never_at_its_default(self) -> None:
        mode = {"type": "string", "enum": ["auto", "off"]}
        ask = {"type": "object", "properties": {"mode": ref("Mode") | {"default": "auto"}}}
        protocol = read({"Ask": ask, "Mode": mode})
        self.assertEqual(app_types.samples(protocol, "Ask", True), [{"mode": "off"}])


if __name__ == "__main__":
    unittest.main()
