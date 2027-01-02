"""Self-tests for scripts/linux-package.py: what the package holds."""

from __future__ import annotations

import importlib.util
import re
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "linux-package.py"
spec = importlib.util.spec_from_file_location("linux_package", SCRIPT)
linux_package = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(linux_package)


class LinuxPackage(unittest.TestCase):
    def test_a_candidate_is_older_than_its_release(self) -> None:
        self.assertEqual(linux_package.debian_version("0.15.0"), "0.15.0")
        self.assertEqual(linux_package.debian_version("0.15.0-rc.1"), "0.15.0~rc.1")
        with self.assertRaises(SystemExit):
            linux_package.debian_version("latest")

    def test_it_asks_for_the_c_library_that_the_app_was_built_with(self) -> None:
        self.assertEqual(
            linux_package.newest_glibc(b"\0GLIBC_2.9\0GLIBC_2.39\0GLIBC_2.4\0GLIBC_PRIVATE\0"),
            "2.39",
        )

    def test_what_it_holds(self) -> None:
        with tempfile.TemporaryDirectory() as at:
            app, servo, root = Path(at, "app"), Path(at, "own"), Path(at, "root")
            app.write_bytes(b"app\0GLIBC_2.39\0")
            servo.write_bytes(b"servo")
            linux_package.stage(app, servo, root, "0.15.0", "arm64")
            files = {
                str(it.relative_to(root)): it.stat().st_mode & 0o777
                for it in root.rglob("*")
                if it.is_file()
            }
            self.assertEqual(
                files,
                {
                    "DEBIAN/conffiles": 0o644,
                    "DEBIAN/control": 0o644,
                    "DEBIAN/md5sums": 0o644,
                    "DEBIAN/postinst": 0o755,
                    "DEBIAN/postrm": 0o755,
                    "DEBIAN/prerm": 0o755,
                    "etc/apparmor.d/servo-app": 0o644,
                    "usr/bin/servo": 0o755,
                    "usr/bin/servo-app": 0o755,
                    "usr/lib/servo-agent-app/update": 0o755,
                    "usr/share/applications/dev.getservo.app.desktop": 0o644,
                    "usr/share/doc/servo-agent-app/copyright": 0o644,
                    "usr/share/icons/hicolor/512x512/apps/dev.getservo.app.png": 0o644,
                    "usr/share/polkit-1/actions/dev.getservo.app.update.policy": 0o644,
                },
            )
            control = (root / "DEBIAN/control").read_text()
            self.assertIn("Architecture: arm64\n", control)
            self.assertIn("libc6 (>= 2.39)", control)

    def test_the_icon_has_the_name_of_the_app(self) -> None:
        config = (linux_package.ROOT / "app/shell/tauri.linux.conf.json").read_text()
        self.assertEqual(re.search(r'"identifier": "([^"]+)"', config)[1], linux_package.ID)


if __name__ == "__main__":
    unittest.main()
