"""Tests for scripts/app-chromium.py."""

from __future__ import annotations

import importlib.util
import plistlib
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "app-chromium.py"
spec = importlib.util.spec_from_file_location("app_chromium", SCRIPT)
assert spec and spec.loader
app_chromium = importlib.util.module_from_spec(spec)
spec.loader.exec_module(app_chromium)


class Signing(unittest.TestCase):
    def test_what_records_may_use_the_microphone_and_no_helper_of_chromium(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            app, built = Path(folder).resolve() / "Servo.app", Path(folder).resolve() / "built"
            (app / "Contents/Helpers").mkdir(parents=True)
            (app / "Contents/Helpers/servo").touch()
            about = {
                "CFBundleIdentifier": "app",
                "CFBundleShortVersionString": "1",
                "CFBundleVersion": "1",
                "LSMinimumSystemVersion": "13",
            }
            (app / "Contents/Info.plist").write_bytes(plistlib.dumps(about))
            (built / "build" / app_chromium.FRAMEWORK).mkdir(parents=True)
            (built / "chromium-helper").touch()
            with (
                mock.patch.object(app_chromium, "sign") as sign,
                mock.patch.object(app_chromium.subprocess, "run"),
                mock.patch.object(app_chromium.sys, "argv", ["", str(app), str(built)]),
            ):
                app_chromium.main()
        allowed = {
            call.args[0].name
            for call in sign.call_args_list
            if app_chromium.MICROPHONE in call.args[1]
        }
        self.assertEqual(allowed, {"Servo.app", "servo"})


if __name__ == "__main__":
    unittest.main()
