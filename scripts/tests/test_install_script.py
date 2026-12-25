"""Tests for docs/public/install.sh, run by each shell that is installed.

`curl`, `uname`, and `sysctl` are stand-ins, and PATH holds nothing but them and
the few tools the script needs, so no test reaches the network or this computer's
own Servo.
"""

from __future__ import annotations

import importlib.util
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
INSTALL = ROOT / "docs" / "public" / "install.sh"
FAKE_CURL = Path(__file__).with_name("fake-curl.sh")
SHELLS = [path for name in ("dash", "bash", "sh") if (path := shutil.which(name))]
TOOLS = (
    "awk cat chmod dirname grep gzip mkdir mktemp mv rm sh tar sha256sum shasum perl env"
).split()

spec = importlib.util.spec_from_file_location("release_assets", ROOT / "scripts/release-assets.py")
assert spec is not None and spec.loader is not None
assets = importlib.util.module_from_spec(spec)
spec.loader.exec_module(assets)

VERSION = "1.2.3"
APPLE = "aarch64-apple-darwin"
INTEL = "x86_64-apple-darwin"
LINUX_ARM = "aarch64-unknown-linux-musl"
LINUX = "x86_64-unknown-linux-musl"


def write_program(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"#!/bin/sh\n{text}\n", encoding="utf-8")
    path.chmod(0o755)


class Computer:
    """A home folder, a PATH, and a release to install from."""

    def __init__(self, root: Path, shell: str) -> None:
        # macOS keeps temporary folders behind a link, which the script resolves.
        root = root.resolve()
        self.shell = shell
        self.home = root / "home"
        self.tools = root / "tools"
        self.release = root / "release"
        self.temporary = root / "tmp"
        for directory in (self.home, self.tools, self.temporary):
            directory.mkdir()
        for tool in TOOLS:
            # The system's own, since a wrapper found on PATH may need more of it.
            if path := shutil.which(tool, path="/usr/bin:/bin"):
                (self.tools / tool).symlink_to(path)
        (self.tools / "curl").symlink_to(FAKE_CURL)
        self.system("Linux", "x86_64")
        self.publish()
        self.local = self.home / ".local/bin"
        self.path = [self.local, self.tools]
        self.environment = {"SHELL": "/bin/zsh", "FAKE_LATEST": VERSION}

    def system(self, name: str, processor: str, translated: str = "0") -> None:
        write_program(
            self.tools / "uname", f'case "$1" in -s) echo {name} ;; -m) echo {processor} ;; esac'
        )
        write_program(self.tools / "sysctl", f"echo {translated}")

    def publish(self, program: str | None = None) -> None:
        shutil.rmtree(self.release, ignore_errors=True)
        for target in assets.TARGETS:
            built = self.temporary / "built"
            write_program(built, program or f'echo "{VERSION} ({target})"')
            assets.pack(VERSION, target, built, self.release)
            built.unlink()
        assets.write_sums(VERSION, self.release)

    def install(self, *arguments: str, script: str | None = None) -> subprocess.CompletedProcess:
        return subprocess.run(
            [self.shell, "-s", "--", *arguments],
            input=INSTALL.read_text(encoding="utf-8") if script is None else script,
            env={
                "HOME": str(self.home),
                "PATH": os.pathsep.join(map(str, self.path)),
                "TMPDIR": str(self.temporary),
                "FAKE_RELEASE": str(self.release),
                "FAKE_VERSION": VERSION,
                **self.environment,
            },
            capture_output=True,
            text=True,
            check=False,
            timeout=60,
        )


class InstallTests(unittest.TestCase):
    def computers(self):
        """One fresh computer for each shell, checked for leftovers afterwards."""
        self.assertTrue(SHELLS)
        for shell in SHELLS:
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as root:
                computer = Computer(Path(root), shell)
                yield computer
                self.assertEqual(list(computer.temporary.iterdir()), [])
                self.assertEqual(list(computer.home.rglob(".servo.*")), [])

    def assert_refused(self, result: subprocess.CompletedProcess, message: str) -> None:
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(message, result.stderr)
        self.assertNotIn("Installed", result.stdout)

    def test_the_newest_release_goes_to_the_local_folder(self) -> None:
        for computer in self.computers():
            result = computer.install()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                result.stdout,
                f"Downloading servo 1.2.3 for {LINUX}\n"
                "Installed servo 1.2.3 to ~/.local/bin/servo. Run servo to start.\n",
            )
            installed = computer.local / "servo"
            self.assertEqual(installed.stat().st_mode & 0o777, 0o755)
            self.assertEqual([entry.name for entry in computer.local.iterdir()], ["servo"])

    def test_each_computer_gets_its_own_file(self) -> None:
        cases = [
            ("Darwin", "arm64", "0", APPLE),
            ("Darwin", "x86_64", "0", INTEL),
            ("Darwin", "x86_64", "1", APPLE),
            ("Linux", "aarch64", "0", LINUX_ARM),
            ("Linux", "x86_64", "0", LINUX),
        ]
        for computer in self.computers():
            for name, processor, translated, target in cases:
                computer.system(name, processor, translated)
                result = computer.install()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"for {target}\n", result.stdout)

    def test_an_unknown_computer_is_refused(self) -> None:
        for computer in self.computers():
            for name, processor in (("FreeBSD", "x86_64"), ("Linux", "riscv64")):
                computer.system(name, processor)
                self.assert_refused(
                    computer.install(), f"no Servo binary for {name} on {processor}"
                )

    def test_a_version_and_a_folder_can_be_chosen(self) -> None:
        for computer in self.computers():
            computer.environment["FAKE_LATEST"] = "9.9.9"
            folder = computer.home / "my programs"
            computer.path.append(folder)
            result = computer.install("--version", VERSION, "--dir", str(folder))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("to ~/my programs/servo.", result.stdout)
            self.assertTrue((folder / "servo").is_file())
            self.assertFalse(computer.local.exists())

    def test_an_installed_servo_is_replaced(self) -> None:
        for computer in self.computers():
            write_program(computer.local / "servo", "echo old")
            self.assertEqual(computer.install().returncode, 0)
            self.assertIn(VERSION, (computer.local / "servo").read_text(encoding="utf-8"))

    def test_a_release_without_the_file_names_cargo(self) -> None:
        for computer in self.computers():
            self.assert_refused(
                computer.install("--version", "0.12.0"),
                "cargo install servo-agent --version 0.12.0 --locked",
            )
            self.assertEqual(list(computer.home.iterdir()), [])

    def test_a_failure_keeps_the_old_servo(self) -> None:
        def change_archive(computer: Computer) -> None:
            with (computer.release / assets.archive_name(VERSION, LINUX)).open("ab") as file:
                file.write(b"more")

        def drop_sum(computer: Computer) -> None:
            (computer.release / "SHA256SUMS").write_text("", encoding="utf-8")

        def lose_network(computer: Computer) -> None:
            computer.environment["FAKE_CURL_STATUS"] = "6"

        cases = {
            "does not match": change_archive,
            "checksum": drop_sum,
            "does not start": lambda computer: computer.publish("exit 1"),
            "wrong version": lambda computer: computer.publish("echo 1.2.4"),
            "could not ask GitHub": lose_network,
        }
        for message, damage in cases.items():
            for computer in self.computers():
                write_program(computer.local / "servo", "echo old")
                damage(computer)
                self.assert_refused(computer.install(), message)
                old = (computer.local / "servo").read_text(encoding="utf-8")
                self.assertIn("echo old", old)

    def test_a_missing_checksum_tool_is_named(self) -> None:
        for computer in self.computers():
            for tool in ("sha256sum", "shasum"):
                (computer.tools / tool).unlink(missing_ok=True)
            self.assert_refused(computer.install(), "sha256sum or shasum is needed")

    @unittest.skipUnless(shutil.which("shasum", path="/usr/bin:/bin"), "needs shasum")
    def test_shasum_is_enough(self) -> None:
        for computer in self.computers():
            (computer.tools / "sha256sum").unlink(missing_ok=True)
            self.assertEqual(computer.install().returncode, 0)

    def test_a_folder_that_cargo_installed_to_is_refused(self) -> None:
        for computer in self.computers():
            cargo = computer.home / ".cargo"
            write_program(cargo / "bin/servo", "echo cargo")
            listed = '[v1]\n"servo-agent 0.12.0 (registry+https://example.com)" = ["servo"]\n'
            (cargo / ".crates.toml").write_text(listed, encoding="utf-8")
            result = computer.install("--dir", str(cargo / "bin"))
            self.assert_refused(result, "Run cargo uninstall servo-agent first")
            # Another program from Cargo in the folder is no reason to refuse it.
            (cargo / ".crates.toml").write_text('[v1]\n"ripgrep 1.0.0 (x)" = ["rg"]\n')
            self.assertEqual(computer.install("--dir", str(cargo / "bin")).returncode, 0)

    def test_another_servo_first_on_the_path_is_named(self) -> None:
        for computer in self.computers():
            other = computer.home / ".cargo/bin"
            write_program(other / "servo", "echo other")
            computer.path.insert(0, other)
            result = computer.install()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("comes first on your PATH: ~/.cargo/bin/servo\n", result.stdout)

    def test_a_folder_off_the_path_gets_the_line_to_add(self) -> None:
        for computer in self.computers():
            computer.path.remove(computer.local)
            line = f"echo 'export PATH=\"{computer.local}:$PATH\"' >> "
            cases = {
                ("Linux", "/bin/zsh"): line + "~/.zshrc",
                ("Linux", "/bin/bash"): line + "~/.bashrc",
                ("Darwin", "/bin/bash"): line + "~/.bash_profile",
                ("Linux", "/usr/bin/fish"): f'fish_add_path "{computer.local}"',
                ("Linux", ""): f'export PATH="{computer.local}:$PATH"',
            }
            for (name, shell), expected in cases.items():
                computer.system(name, "x86_64")
                computer.environment["SHELL"] = shell
                result = computer.install()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"  {expected}\n", result.stdout)
                self.assertTrue(result.stdout.endswith("Run servo to start.\n"))
            self.assertEqual([entry.name for entry in computer.home.iterdir()], [".local"])

    def test_a_script_that_was_cut_off_does_nothing(self) -> None:
        text = INSTALL.read_text(encoding="utf-8")
        ending = 'main "$@"\n'
        self.assertTrue(text.endswith("\n}\n\n" + ending))
        # At the start of each line, and everywhere in the last one.
        cuts = [index + 1 for index, letter in enumerate(text) if letter == "\n"][:-1:20]
        cuts += range(len(text) - len(ending) - 3, len(text) - len(ending) + 4)
        for computer in self.computers():
            for cut in cuts:
                computer.install(script=text[:cut])
                self.assertEqual(list(computer.home.iterdir()), [], f"cut at {cut}")

    def test_bad_usage(self) -> None:
        cases = {
            ("--force",): (2, "unknown argument: --force"),
            ("--dir",): (2, "--dir needs a value"),
            ("--version", ""): (2, "--version needs a value"),
            ("--version", "../1.2.3"): (1, "not a Servo version"),
        }
        for computer in self.computers():
            for arguments, (status, message) in cases.items():
                result = computer.install(*arguments)
                self.assertEqual(result.returncode, status)
                self.assertIn(message, result.stderr)
            self.assertEqual(list(computer.home.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
