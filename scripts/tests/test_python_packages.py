"""Self-tests for scripts/python-packages.py."""

from __future__ import annotations

import importlib.util
import re
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "python-packages.py"
spec = importlib.util.spec_from_file_location("python_packages", SCRIPT)
packages = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(packages)

INFO = "servo_agent_sdk-1.2.3.dist-info"
WHEEL = "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n"


class PackTests(unittest.TestCase):
    def tagged(self, about: str) -> tuple[str, zipfile.ZipFile]:
        place = tempfile.TemporaryDirectory()
        self.addCleanup(place.cleanup)
        wheel = Path(place.name) / "servo_agent_sdk-1.2.3-py3-none-any.whl"
        with zipfile.ZipFile(wheel, "w") as made:
            made.writestr("servo_agent_sdk/__init__.py", "")
            made.writestr(f"{INFO}/WHEEL", about)
            made.writestr(f"{INFO}/RECORD", "old")
        tags = packages.PLATFORMS["x86_64-unknown-linux-musl"]
        made = packages.tagged(wheel, tags, b"program", b"license", Path(place.name))
        opened = zipfile.ZipFile(made)
        self.addCleanup(opened.close)
        return made.name, opened

    def test_a_wheel_is_for_its_platform_and_has_the_program(self) -> None:
        name, wheel = self.tagged(WHEEL)
        both = "manylinux_2_17_x86_64.musllinux_1_1_x86_64"
        self.assertEqual(name, f"servo_agent_sdk-1.2.3-py3-none-{both}.whl")
        about = wheel.read(f"{INFO}/WHEEL").decode()
        self.assertIn("Purelib: false\nTag: py3-none-manylinux_2_17_x86_64\nTag: ", about)
        self.assertNotIn("any", about.split("Tag", 1)[1].replace("manylinux", ""))
        program = wheel.getinfo("servo_agent_sdk/bin/servo")
        self.assertEqual(program.external_attr >> 16, 0o100755)
        record = wheel.read(f"{INFO}/RECORD").decode().splitlines()
        self.assertEqual({line.split(",")[0] for line in record}, set(wheel.namelist()))

    def test_a_wheel_of_another_form_is_refused(self) -> None:
        with self.assertRaises(packages.PackError):
            self.tagged("Root-Is-Purelib: true\nTag: cp313-none-any\n")

    def test_there_is_a_program_for_each_archive_of_a_release(self) -> None:
        text = (packages.ROOT / "scripts/release-assets.py").read_text()
        targets = re.search(r"TARGETS = \((.*?)\)", text, re.S)
        assert targets is not None
        self.assertEqual(set(re.findall(r'"(.*?)"', targets[1])), set(packages.PLATFORMS))


if __name__ == "__main__":
    unittest.main()
