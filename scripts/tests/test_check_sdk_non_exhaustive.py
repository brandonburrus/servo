"""Self-tests for scripts/check-sdk-non-exhaustive.py against fixture sources."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "check-sdk-non-exhaustive.py"
spec = importlib.util.spec_from_file_location("check_sdk_non_exhaustive", SCRIPT)
checker = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(checker)


class NonExhaustiveTest(unittest.TestCase):
    def run_case(self, source: str, allow: dict[str, str] | None = None) -> list[str]:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "sdk" / "src").mkdir(parents=True)
            (root / "sdk" / "src" / "lib.rs").write_text(source)
            return checker.offenders(root, allow or {})

    def test_marked_types_pass(self) -> None:
        source = """
            /// Docs.
            #[derive(Clone)]
            #[non_exhaustive]
            pub struct Open { pub id: String }

            #[non_exhaustive]
            #[derive(Debug)]
            pub enum Kind { A, B }
        """
        self.assertEqual(self.run_case(source), [])

    def test_unmarked_struct_with_a_public_field_is_reported_with_its_line(self) -> None:
        source = "#[derive(Clone)]\npub struct Open {\n    pub id: String,\n}\n"
        self.assertEqual(
            self.run_case(source),
            ["protocol/src/lib.rs:2: pub struct Open has public fields and no #[non_exhaustive]"],
        )

    def test_unmarked_enum_is_reported(self) -> None:
        self.assertEqual(
            self.run_case("pub enum Kind { A }\n"),
            ["protocol/src/lib.rs:1: pub enum Kind has no #[non_exhaustive]"],
        )

    def test_unmarked_tuple_and_generic_structs_are_reported(self) -> None:
        source = """
            pub struct Id(pub String);
            pub struct Boxed<F: Fn() -> u8> where F: Send { pub run: F }
        """
        reported = self.run_case(source)
        self.assertEqual(len(reported), 2, reported)
        self.assertIn("pub struct Id ", reported[0])
        self.assertIn("pub struct Boxed ", reported[1])

    def test_types_a_plugin_cannot_depend_on_the_shape_of_pass(self) -> None:
        source = """
            pub struct Private { id: String, pub(crate) name: String }
            pub struct Newtype(String);
            pub struct Narrowed(pub(crate) String);
            pub struct Unit;
            pub(crate) struct Internal { pub id: String }
            pub(super) enum Hidden { A }
        """
        self.assertEqual(self.run_case(source), [])

    def test_the_attribute_named_in_a_comment_or_string_does_not_count(self) -> None:
        source = """
            /// Unlike #[non_exhaustive] types, `{` stays closed.
            /* #[non_exhaustive] */
            #[doc = "#[non_exhaustive]"]
            pub enum Kind { A }
        """
        self.assertEqual(len(self.run_case(source)), 1)

    def test_literals_holding_delimiters_do_not_derail_the_scan(self) -> None:
        source = """
            const A: char = '{';
            const B: &str = r#"pub enum Fake { "#;
            fn f<'a>(x: &'a str) -> &'a str { x }
            pub enum Real { A }
        """
        reported = self.run_case(source)
        self.assertEqual(len(reported), 1, reported)
        self.assertIn("pub enum Real ", reported[0])

    def test_test_modules_are_skipped(self) -> None:
        source = """
            #[cfg(test)]
            mod tests {
                pub struct Fake { pub id: String }
            }
            pub enum Real { A }
        """
        reported = self.run_case(source)
        self.assertEqual(len(reported), 1, reported)
        self.assertIn("pub enum Real ", reported[0])

    def test_an_allowed_type_passes(self) -> None:
        allow = {"protocol/src/lib.rs::Kind": "closed on purpose"}
        self.assertEqual(self.run_case("pub enum Kind { A }\n", allow), [])

    def test_an_allow_entry_that_excuses_nothing_is_reported(self) -> None:
        allow = {"protocol/src/lib.rs::Gone": "removed", "protocol/src/lib.rs::Open": "since marked"}
        source = "#[non_exhaustive]\npub struct Open { pub id: String }\n"
        self.assertEqual(
            self.run_case(source, allow),
            [
                "allow list entry protocol/src/lib.rs::Gone excuses nothing; remove it",
                "allow list entry protocol/src/lib.rs::Open excuses nothing; remove it",
            ],
        )

    def test_a_missing_source_tree_is_an_error_rather_than_a_pass(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            with self.assertRaises(SystemExit):
                checker.offenders(Path(temporary), {})


if __name__ == "__main__":
    unittest.main()
