#!/usr/bin/env python3
"""Enforce the plugin dependency rule.

A plugin may depend on ``servo-agent-plugin-sdk``, the ``servo-agent-protocol``
below it, and third-party crates, but never on ``servo-agent-core``, the CLI, another plugin, or any other ``servo-agent-*``
crate. The test-only fixture plugin is held to the same rule. The check uses the
resolved dependency graph from ``cargo metadata`` so target-specific tables,
renamed packages, optional and feature-gated edges, dev/build dependencies, and
transitive paths cannot hide a forbidden dependency.

The rule keeps a frontend plugin from linking the terminal frontend into the
desktop surface, and keeps the MIT/FSL split honest
(spec/adr/0010-publishable-crates.md).
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from collections import deque
from pathlib import Path
from typing import Any

ALLOWED = {"servo-agent-plugin-sdk", "servo-agent-protocol"}
PREFIX = "servo-agent"


def workspace_root(start: Path) -> Path:
    for candidate in (start, *start.parents):
        if (candidate / "Cargo.toml").is_file() and (candidate / "plugins").is_dir():
            return candidate
    raise SystemExit("check-plugin-deps: no workspace root found")


def is_plugin_manifest(manifest: Path, root: Path) -> bool:
    try:
        relative = manifest.resolve().relative_to(root.resolve())
    except ValueError:
        return False
    parts = relative.parts
    return (len(parts) == 3 and parts[0] == "plugins" and parts[2] == "Cargo.toml") or parts == (
        "testing",
        "fixture-plugin",
        "Cargo.toml",
    )


def metadata_for(root: Path) -> dict[str, Any]:
    command = ["cargo", "metadata", "--format-version", "1"]
    if (root / "Cargo.lock").is_file():
        command.append("--locked")
    completed = subprocess.run(
        command,
        cwd=root,
        check=False,
        text=True,
        capture_output=True,
    )
    if completed.returncode != 0:
        sys.stderr.write(completed.stderr)
        raise SystemExit("check-plugin-deps: cargo metadata failed")
    return json.loads(completed.stdout)


def forbidden(name: str) -> bool:
    return name.startswith(PREFIX) and name not in ALLOWED


def offenders(metadata: dict[str, Any], root: Path) -> tuple[int, list[str]]:
    packages = {package["id"]: package for package in metadata["packages"]}
    by_name: dict[str, list[dict[str, Any]]] = {}
    for package in packages.values():
        by_name.setdefault(package["name"], []).append(package)

    plugins = [
        package
        for package in packages.values()
        if package["id"] in metadata["workspace_members"]
        and is_plugin_manifest(Path(package["manifest_path"]), root)
    ]
    plugins.sort(key=lambda package: package["name"])

    problems: list[str] = []
    for plugin in plugins:
        start = plugin["name"]
        # BFS over every declared dependency edge, not only the edges active on
        # the host: optional, target-specific, dev, and build edges all count.
        queue: deque[tuple[str, tuple[str, ...]]] = deque([(start, (start,))])
        seen: set[str] = {start}
        while queue:
            current, path = queue.popleft()
            for package in by_name.get(current, ()):
                for dependency in package.get("dependencies", ()):
                    name = dependency["name"]
                    next_path = (*path, name)
                    if forbidden(name):
                        problems.append(
                            f"{plugin['name']}: forbidden dependency {' -> '.join(next_path)}"
                        )
                        continue
                    if name not in seen:
                        seen.add(name)
                        queue.append((name, next_path))
    # Deduplicate while preserving order.
    unique = list(dict.fromkeys(problems))
    return len(plugins), unique


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Enforce the plugin dependency rule")
    parser.add_argument("--root", type=Path, help="workspace root (defaults to this checkout)")
    args = parser.parse_args(argv)
    root = args.root.resolve() if args.root else workspace_root(Path(__file__).resolve().parent)
    count, problems = offenders(metadata_for(root), root)
    if problems:
        print("plugin dependency rule violated:", file=sys.stderr)
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        print(f"allowed servo crates: {', '.join(sorted(ALLOWED))}", file=sys.stderr)
        return 1
    print(f"plugin dependency rule: ok ({count} plugins)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
