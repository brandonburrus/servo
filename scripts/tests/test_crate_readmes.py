"""Tests for scripts/crate-readmes.py, and the check that every README is current."""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "crate-readmes.py"
SPEC = importlib.util.spec_from_file_location("crate_readmes", SCRIPT)
assert SPEC and SPEC.loader
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

BASE = """# Servo

<img src=".github/banner.png" />

## Install

Run it.

## Design Philosophy

Three tenets.

> [!NOTE]
> Experimental.

## License

Several.
"""


def render(license_id: str = "MIT", description: str = "A crate") -> str:
    package = {"name": "example", "license": license_id, "description": description}
    return MODULE.render(BASE, package)


class CrateReadmeTests(unittest.TestCase):
    def test_every_crate_readme_is_current(self) -> None:
        self.assertEqual(MODULE.main(["--check"]), 0, "run `task readmes`")

    def test_a_crate_gets_the_base_with_its_own_license(self) -> None:
        site = "https://github.com/brandonburrus/servo"
        self.assertEqual(
            render(),
            f"""# Servo

<img src="{site}/raw/HEAD/.github/banner.png" />

## Install

Run it.

> [!NOTE]
> Experimental.

## License

`example` is [MIT]({site}/blob/main/LICENSE-MIT).
""",
        )

    def test_a_placeholder_says_so_before_the_install_steps(self) -> None:
        text = render(description="Placeholder for a plugin.")
        self.assertIn(f"{MODULE.PLACEHOLDER}## Install", text)
        self.assertNotIn(MODULE.PLACEHOLDER, render())

    def test_an_unknown_license_or_a_missing_section_fails(self) -> None:
        with self.assertRaises(SystemExit):
            render(license_id="GPL-3.0")
        with self.assertRaises(SystemExit):
            MODULE.replace_section(BASE, "Usage", None)


if __name__ == "__main__":
    unittest.main()
