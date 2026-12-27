#!/usr/bin/env python3
"""Enforce the per-crate line-coverage floors.

Coverage is measured by ``task coverage`` (``cargo-llvm-cov`` over the unit and
integration suite; ``servo-agent-e2e`` is excluded) and this script turns the lcov it
writes into a gate: every measured crate must reach its floor, and the table it
prints is what the CI job appends to the run summary. CI runs the suite in parts, each
with a report of its own, and a line is covered when any of them ran it.

The floors are a ratchet, not an aspiration. A crate sits at its floor from the
day the gate lands, and the way to raise one is to write the tests and raise the
number here in the same change. Files and crates are matched by the manifest that
owns them, so moving a module between directories cannot move its coverage out
from under a threshold.

``servo-agent-core`` carries the strictest floor because it is the loop itself: a path
through it that no test reaches is a path nobody has watched work. Everything
else, including the frontends, is held to the same lower floor.

A crate with no executable lines (the ``servo-agent-plugin-jobs`` stub) is skipped: a
percentage of zero is not zero coverage. Nothing else is skipped, and no file is
excluded from the measurement itself.

The one crate measured but not gated is ``servo-agent-fixture-plugin``: it exists only
to be installed by tests, so a line floor on it grades the fakes its own tests
need rather than anything a person runs. Its real behaviour is the end-to-end
suite's, and that suite is outside this measurement. It still appears in the
table, so a drop is visible; it just cannot fail the gate.

A pull request runs only the tests it can break, so CI names the crates it changed
with ``--only``. All the tests that cover those ran. The rest were measured by a part of
their tests, so they are left out.
"""

from __future__ import annotations

import argparse
import sys
import tomllib
from dataclasses import dataclass
from fractions import Fraction
from pathlib import Path

# The floors, as whole percentages. Change one only together with the tests that
# make the new number true; `DEFAULT` covers every crate not named here.
THRESHOLDS = {"servo-agent-core": 95}
DEFAULT = 85

# Measured and reported, but never a reason to fail: test-only crates, whose lines
# are the scaffolding their own tests have to declare.
UNENFORCED = {"servo-agent-fixture-plugin"}


@dataclass
class Crate:
    """The executable lines one crate contributed to the measurement."""

    name: str
    total: int = 0
    covered: int = 0

    @property
    def percent(self) -> Fraction:
        return Fraction(self.covered * 100, self.total) if self.total else Fraction(0)

    @property
    def floor(self) -> int:
        return THRESHOLDS.get(self.name, DEFAULT)

    @property
    def gated(self) -> bool:
        return self.name not in UNENFORCED

    @property
    def passes(self) -> bool:
        # Compare exactly: a crate at 84.995% must fail a floor of 85, and float
        # rounding on the way to a display value is not allowed to decide that.
        return not self.gated or self.covered * 100 >= self.floor * self.total


def workspace_root(start: Path) -> Path:
    for candidate in (start, *start.parents):
        if (candidate / "Cargo.toml").is_file() and (candidate / "plugins").is_dir():
            return candidate
    raise SystemExit("check-coverage: no workspace root found")


def crate_of(manifest: Path) -> str:
    package = tomllib.loads(manifest.read_text()).get("package", {})
    return package.get("name", manifest.parent.name)


def manifests(root: Path) -> dict[Path, str]:
    """Every crate directory in the workspace, mapped to its package name."""
    found = {}
    for manifest in root.rglob("Cargo.toml"):
        relative = manifest.relative_to(root)
        if any(part in {"target", "node_modules", ".git"} for part in relative.parts):
            continue
        found[manifest.parent] = crate_of(manifest)
    return found


def read_lcov(paths: list[Path], owners: dict[Path, str]) -> dict[str, Crate]:
    """The executable lines of every crate, over the reports of all parts of a run."""
    # Deepest first: a file belongs to the nearest manifest above it, and a nested
    # crate must not be claimed by the workspace member that contains it.
    by_depth = sorted(owners.items(), key=lambda item: -len(item[0].parts))
    lines: dict[Path, dict[str, bool]] = {}
    for path in paths:
        covered: dict[str, bool] = {}
        for line in path.read_text().splitlines():
            if line.startswith("SF:"):
                # Resolved once per file: doing it per line cost most of a minute.
                covered = lines.setdefault(Path(line[3:]).resolve(), {})
            elif line.startswith("DA:"):
                number, count = line[3:].split(",", 1)
                covered[number] = covered.get(number, False) or int(count) > 0

    crates: dict[str, Crate] = {}
    for source, covered in lines.items():
        # None outside the workspace: an instrumented dependency, not ours.
        owner = next(
            (crate for directory, crate in by_depth if source.is_relative_to(directory)),
            None,
        )
        if owner is not None and covered:
            crate = crates.setdefault(owner, Crate(owner))
            crate.total += len(covered)
            crate.covered += sum(covered.values())
    return crates


def table(crates: list[Crate]) -> str:
    rows = ["| Crate | Lines | Covered | Coverage | Floor |", "|---|---|---|---|---|"]
    for crate in crates:
        floor = f"{crate.floor}%" if crate.gated else "not gated"
        rows.append(
            f"| `{crate.name}` | {crate.total} | {crate.covered} "
            f"| {float(crate.percent):.2f}% | {floor} |"
        )
    return "\n".join(rows)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "lcov",
        type=Path,
        nargs="+",
        help="the lcov files cargo-llvm-cov wrote, one for each part of the run",
    )
    parser.add_argument(
        "--only",
        metavar="CRATES",
        help="hold only these crates to their floor, given in one argument (default: all)",
    )
    parser.add_argument(
        "--summary",
        type=Path,
        help="append the markdown table here (CI passes $GITHUB_STEP_SUMMARY)",
    )
    artifacts = parser.parse_args()

    for lcov in artifacts.lcov:
        if not lcov.is_file():
            print(
                f"check-coverage: {lcov} does not exist; run `task coverage`",
                file=sys.stderr,
            )
            return 1

    root = workspace_root(Path(__file__).resolve().parent)
    crates = read_lcov(artifacts.lcov, manifests(root))
    if not crates:
        print(
            "check-coverage: the lcov has no records for this workspace; "
            "the measurement, not the thresholds, is what broke",
            file=sys.stderr,
        )
        return 1

    only = None if artifacts.only is None else set(artifacts.only.split())
    if only is not None and (unknown := only - set(crates)):
        # A crate without a line, or one that no longer runs a test.
        print(f"no records for: {', '.join(sorted(unknown))}\n")
    measured = sorted(
        (crate for crate in crates.values() if only is None or crate.name in only),
        key=lambda crate: crate.name,
    )
    skipped = [crate for crate in measured if crate.total == 0]
    measured = [crate for crate in measured if crate.total > 0]

    report = table(measured)
    print(report)
    if skipped:
        print(f"\nno executable lines (skipped): {', '.join(c.name for c in skipped)}")
    if artifacts.summary:
        with artifacts.summary.open("a") as summary:
            summary.write("\n### Line coverage\n\n")
            summary.write(report)
            summary.write("\n")

    failed = [crate for crate in measured if not crate.passes]
    gated = [crate for crate in measured if crate.gated]
    unenforced = [crate for crate in measured if not crate.gated]
    if failed:
        print("\ncoverage below the floor:", file=sys.stderr)
        for crate in failed:
            needed = -(-crate.floor * crate.total // 100) - crate.covered
            print(
                f"  {crate.name}: {float(crate.percent):.2f}%, "
                f"needs {needed} more covered lines for {crate.floor}%",
                file=sys.stderr,
            )
        return 1
    print(f"\ncoverage: {len(gated)} crates at or above their floor", end="")
    if unenforced:
        names = ", ".join(crate.name for crate in unenforced)
        print(f" ({names} measured, not gated)", end="")
    print()
    return 0


if __name__ == "__main__":
    sys.exit(main())
