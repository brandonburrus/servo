"""Self-tests for scripts/check-session-handles.py against fixture sources."""

from __future__ import annotations

import importlib.util
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "check-session-handles.py"
spec = importlib.util.spec_from_file_location("check_session_handles", SCRIPT)
checker = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(checker)

SESSION = """
pub trait SessionRef {
    fn id(&self) -> u8;

    fn goes_on(&self) -> bool {
        false
    }
}
pub trait SessionOps {}
pub trait SessionDriver {}
"""


class SessionHandlesTest(unittest.TestCase):
    def gaps(self, answered: str, named: str) -> list[str]:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "plugin-sdk" / "src").mkdir(parents=True)
            (root / "plugin-sdk" / "src" / "session.rs").write_text(SESSION)
            (root / "plugin-sdk" / "src" / "frontend.rs").write_text(
                "pub trait FrontendServices {}\n"
            )
            (root / "it.rs").write_text(f"impl SessionRef for It {{\n{answered}}}\n")
            return checker.gaps(root, {"it.rs::It": {"SessionRef": named}})

    def test_every_method_is_answered_or_named(self) -> None:
        both = "    fn id(&self) -> u8 {}\n    fn goes_on(&self) -> bool {}\n"
        one = both[: both.index("    fn goes_on")]
        self.assertEqual(self.gaps(both, ""), [])
        self.assertEqual(self.gaps(one, "goes_on"), [])
        self.assertIn("does not answer SessionRef::goes_on", self.gaps(one, "")[0])
        self.assertIn("answers SessionRef::goes_on", self.gaps(both, "goes_on")[0])

    def test_what_a_macro_writes_is_read_too(self) -> None:
        inside = (
            "macro_rules! handles {\n    ($it:ty) => {\n"
            "        impl SessionRef for $it {\n            fn id(&self) -> u8 {}\n        }\n"
            "    };\n}\n"
        )
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "plugin-sdk" / "src").mkdir(parents=True)
            (root / "plugin-sdk" / "src" / "session.rs").write_text(SESSION)
            (root / "plugin-sdk" / "src" / "frontend.rs").write_text(
                "pub trait FrontendServices {}\n"
            )
            (root / "it.rs").write_text(inside)
            found = checker.gaps(root, {"it.rs::$it": {"SessionRef": ""}})
        self.assertEqual(len(found), 1)
        self.assertIn("does not answer SessionRef::goes_on", found[0])

    def test_a_command_says_whether_it_reaches_the_network(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / "plugins" / "x" / "src" / "command.rs"
            source.parent.mkdir(parents=True)
            source.write_text("impl Command for Quiet {\n    fn spec(&self) {}\n}\n")
            self.assertIn("Quiet does not say", checker.silent_commands(Path(temporary))[0])
            source.write_text("impl Command for Says {\n    fn has_network(&self) {}\n}\n")
            self.assertEqual(checker.silent_commands(Path(temporary)), [])


if __name__ == "__main__":
    unittest.main()
