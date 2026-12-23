"""Self-tests for scripts/publish-plan.py."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "publish-plan.py"
spec = importlib.util.spec_from_file_location("publish_plan", SCRIPT)
assert spec is not None and spec.loader is not None
publish_plan = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publish_plan)


def package(
    name: str,
    publish: list[str] | None = None,
    *,
    published: bool = True,
    dependencies: list[dict[str, object]] | None = None,
) -> tuple[dict[str, object], str]:
    if not published:
        publish = []
    data: dict[str, object] = {
        "id": f"path+file:///workspace/{name}#0.1.0",
        "name": name,
        "publish": publish,
        "dependencies": dependencies or [],
    }
    return data, str(data["id"])


def metadata(
    packages: list[tuple[dict[str, object], str]], members: list[str] | None = None
) -> dict[str, object]:
    return {
        "workspace_members": members if members is not None else [member for _, member in packages],
        "packages": [data for data, _ in packages],
    }


def path_dependency(name: str, *, kind: str | None = None) -> dict[str, object]:
    return {"name": name, "path": f"/workspace/{name}", "kind": kind}


class PublishPlanTest(unittest.TestCase):
    def test_published_flags_choose_the_set(self) -> None:
        workspace = metadata(
            [
                package("true-only"),
                package("registry-list", ["crates-io"]),
                package("unpublished", published=False),
            ]
        )
        self.assertEqual(publish_plan.plan(workspace), ["registry-list", "true-only"])

    def test_order_follows_workspace_path_dependencies(self) -> None:
        workspace = metadata(
            [
                package("cli", dependencies=[path_dependency("core"), path_dependency("sdk")]),
                package("core", dependencies=[path_dependency("sdk")]),
                package("sdk"),
                package("plugin", dependencies=[path_dependency("sdk")]),
            ]
        )
        order = publish_plan.plan(workspace)
        self.assertEqual(order, ["sdk", "core", "cli", "plugin"])

    def test_order_ignores_registry_dependencies_and_breaks_ties_alphabetically(self) -> None:
        workspace = metadata(
            [
                package("zeta", dependencies=[{"name": "serde", "path": None}]),
                package("alpha"),
                package("middle"),
            ]
        )
        self.assertEqual(publish_plan.plan(workspace), ["alpha", "middle", "zeta"])

    def test_published_dependency_on_unpublished_workspace_crate_fails(self) -> None:
        workspace = metadata(
            [
                package("cli", dependencies=[path_dependency("fixture")]),
                package("fixture", published=False),
            ]
        )
        with self.assertRaisesRegex(
            publish_plan.PlanError,
            r"published crate cli depends on unpublished workspace crate fixture",
        ):
            publish_plan.plan(workspace)

    def test_path_dependency_outside_the_workspace_fails(self) -> None:
        workspace = metadata([package("cli", dependencies=[path_dependency("outside")])])
        with self.assertRaisesRegex(publish_plan.PlanError, r"not a workspace package"):
            publish_plan.plan(workspace)

    def test_cycle_fails(self) -> None:
        workspace = metadata(
            [
                package("first", dependencies=[path_dependency("second")]),
                package("second", dependencies=[path_dependency("first")]),
            ]
        )
        with self.assertRaisesRegex(
            publish_plan.PlanError, r"cycle among published crates: first, second"
        ):
            publish_plan.plan(workspace)

    def test_missing_member_package_fails(self) -> None:
        passed, member = package("cli")
        workspace = metadata([(passed, member)], members=[member, "gone"])
        with self.assertRaisesRegex(publish_plan.PlanError, r"workspace member 'gone' is missing"):
            publish_plan.plan(workspace)

    def test_non_crates_io_registry_fails(self) -> None:
        workspace = metadata([package("private", ["internal-registry"])])
        with self.assertRaisesRegex(publish_plan.PlanError, r"publishes only to internal-registry"):
            publish_plan.plan(workspace)

    def test_cli_prints_order_from_metadata_file_and_stdin(self) -> None:
        workspace = metadata(
            [
                package("b", dependencies=[path_dependency("a")]),
                package("a"),
                package("testkit", published=False),
            ]
        )
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "metadata.json"
            path.write_text(json.dumps(workspace))
            from_file = subprocess.run(
                [sys.executable, str(SCRIPT), "--metadata", str(path), "--list"],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertEqual(from_file.stdout, "a\nb\n")
            unpublished = subprocess.run(
                [sys.executable, str(SCRIPT), "--metadata", str(path), "--unpublished"],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertEqual(unpublished.stdout, "testkit\n")
        from_stdin = subprocess.run(
            [sys.executable, str(SCRIPT)],
            input=json.dumps(workspace),
            check=True,
            capture_output=True,
            text=True,
        )
        self.assertEqual(from_stdin.stdout, "a\nb\n")


if __name__ == "__main__":
    unittest.main()
