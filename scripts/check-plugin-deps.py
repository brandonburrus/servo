#!/usr/bin/env python3
"""Enforce the plugin dependency rule.

A plugin is only supposed to reach the harness through published contracts, so it
may depend on the two MIT crates and anything third-party, but never on
``servo-core`` or another plugin. The test-only fixture plugin is held to the same
rule, so it cannot quietly reach past the contract the real ones are limited to. The rule is what keeps the desktop surface from
dragging the terminal one in, and what keeps the MIT/FSL split honest
(spec/adr/0006-licensing.md).
"""

from __future__ import annotations

import sys
import tomllib
from pathlib import Path

ALLOWED = {"servo-plugin-api", "servo-protocol"}
TABLE_KINDS = ("dependencies", "dev-dependencies", "build-dependencies")
PLUGIN_GLOBS = ("plugins/*/Cargo.toml", "testing/fixture-plugin/Cargo.toml")


def workspace_root(start: Path) -> Path:
    for candidate in (start, *start.parents):
        if (candidate / "Cargo.toml").is_file() and (candidate / "plugins").is_dir():
            return candidate
    raise SystemExit("check-plugin-deps: no workspace root found")


def offenders(manifest: Path, root: Path) -> list[str]:
    data = tomllib.loads(manifest.read_text())
    where = manifest.relative_to(root).parent
    found = []
    for kind in TABLE_KINDS:
        for name in data.get(kind, {}):
            if name.startswith("servo") and name not in ALLOWED:
                found.append(f"{where}: {kind} {name}")
    return found


def main() -> int:
    root = workspace_root(Path(__file__).resolve().parent)
    problems = []
    manifests = [manifest for glob in PLUGIN_GLOBS for manifest in sorted(root.glob(glob))]
    for manifest in manifests:
        problems.extend(offenders(manifest, root))
    if problems:
        print("plugin dependency rule violated:", file=sys.stderr)
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        print(f"allowed servo crates: {', '.join(sorted(ALLOWED))}", file=sys.stderr)
        return 1
    print(f"plugin dependency rule: ok ({len(manifests)} plugins)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
