"""Self-tests for scripts/release-steps.py."""

from __future__ import annotations

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "release-steps.py"
spec = importlib.util.spec_from_file_location("release_steps", SCRIPT)
assert spec is not None and spec.loader is not None
steps = importlib.util.module_from_spec(spec)
spec.loader.exec_module(steps)

VERSION = "1.2.3"
COMMIT = "a" * 40
OTHER = "b" * 40


class GitHub:
    """Stands in for `gh`, and keeps what was made."""

    def __init__(self) -> None:
        self.releases: list[dict[str, Any]] = []
        self.tags: dict[str, str] = {}
        self.runs: list[dict[str, str]] = []
        self.pulls: list[dict[str, Any]] = []
        self.comments: list[tuple[str, str]] = []
        self.made: list[str] = []
        self.started: list[tuple[str, ...]] = []
        self.immutable = True

    def __call__(self, *arguments: str, stdin: str | None = None) -> str:
        if arguments[0] == "workflow":
            self.started.append(arguments[2:])
            return ""
        if arguments[:2] == ("release", "edit"):
            self.releases[0].update(draft=False, immutable=self.immutable)
            return ""
        path = arguments[1].removeprefix(f"{steps.API}/")
        return json.dumps(self.answer(path, json.loads(stdin) if stdin else None))

    def answer(self, path: str, body: dict[str, Any] | None) -> Any:
        if body is not None:
            self.made.append(path)
        match path.split("?")[0].split("/"):
            case ["releases"] if body is not None:
                self.releases.append(body)
                return body
            case ["releases"]:
                size, page = (int(part.split("=")[1]) for part in path.split("?")[1].split("&"))
                return self.releases[(page - 1) * size : page * size]
            case ["releases", "tags", tag]:
                return next(entry for entry in self.releases if entry["tag_name"] == tag)
            case ["git", "matching-refs", "tags", tag]:
                return [
                    {"ref": f"refs/tags/{name}", "object": {"type": "tag", "sha": name}}
                    for name in self.tags
                    if name.startswith(tag)
                ]
            case ["git", "tags", name]:
                return {"object": {"sha": self.tags[name]}}
            case ["git", "tags"]:
                assert body is not None
                self.pending = body
                return {"sha": "c" * 40}
            case ["git", "refs"]:
                assert body is not None
                self.tags[body["ref"].removeprefix("refs/tags/")] = self.pending["object"]
                return {}
            case ["actions", "workflows", "release.yml", "runs"]:
                return {"total_count": len(self.runs), "workflow_runs": self.runs}
            case ["commits", _, "pulls"]:
                return self.pulls
            case ["issues", number, "comments"]:
                assert body is not None
                self.comments.append((number, body["body"]))
                return {}
        raise AssertionError(f"unexpected request: {path}")


class NotesTests(unittest.TestCase):
    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.pages = self.root / "docs/content/changelog"
        self.pages.mkdir(parents=True)

    def test_the_front_matter_goes_and_site_links_become_whole(self) -> None:
        page = "---\ntitle: Servo\n---\n\nSee [it](/docs/a) and [that](https://x.dev/).\n\n---\n"
        (self.pages / "1-2-3-rc-1.md").write_text(page, encoding="utf-8")
        self.assertEqual(
            steps.notes("1.2.3-rc.1", self.root),
            "See [it](https://getservo.dev/docs/a) and [that](https://x.dev/).\n\n---\n",
        )

    def test_a_missing_or_empty_page_is_refused(self) -> None:
        with self.assertRaisesRegex(steps.StepError, "does not exist"):
            steps.notes(VERSION, self.root)
        (self.pages / "1-2-3.md").write_text("---\ntitle: Servo\n---\n\n", encoding="utf-8")
        with self.assertRaisesRegex(steps.StepError, "no notes"):
            steps.notes(VERSION, self.root)


class ReleasedVersionTests(unittest.TestCase):
    def version(
        self, subject: str, current: str = VERSION, version: str = VERSION, listed: str = VERSION
    ) -> str | None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            (root / "docs").mkdir()
            manifest = {"current": current, "releases": [{"version": listed}]}
            (root / "docs/versions.json").write_text(json.dumps(manifest))
            (root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
            with mock.patch.object(steps, "run", return_value=f"{subject}\n"):
                result = steps.released_version(COMMIT, root)
        assert result is None or isinstance(result, str)
        return result

    def test_only_the_release_commit_of_this_version_counts(self) -> None:
        for subject in ("chore: release v1.2.3", "chore: release v1.2.3 (#12)"):
            self.assertEqual(self.version(subject), VERSION)
        for subject in (
            "docs: fix the manifest",
            "chore: release v1.2.30 (#12)",
            "chore: release v1x2x3",
            'Revert "chore: release v1.2.3 (#12)" (#13)',
        ):
            with self.subTest(subject=subject):
                self.assertIsNone(self.version(subject))

    def test_a_manifest_of_another_version_is_refused(self) -> None:
        with self.assertRaisesRegex(steps.StepError, "names 1.2.2"):
            self.version("chore: release v1.2.3", current="1.2.2")

    def test_a_candidate_is_listed_and_never_current(self) -> None:
        candidate = "1.3.0-rc.1"
        subject = f"chore: release v{candidate}"
        self.assertEqual(self.version(subject, version=candidate, listed=candidate), candidate)
        with self.assertRaisesRegex(steps.StepError, "does not list 1.3.0-rc.1"):
            self.version(subject, version=candidate)


class StepsTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self.github = GitHub()
        for name, value in {"gh": self.github, "notes": lambda _: "The notes.\n"}.items():
            patch = mock.patch.object(steps, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def release(self, draft: bool, version: str = VERSION) -> None:
        entry = {"tag_name": f"v{version}", "draft": draft, "immutable": not draft}
        self.github.releases = [entry]


class StartTests(StepsTestCase):
    def start(self, version: str | None = VERSION) -> str:
        with mock.patch.object(steps, "released_version", return_value=version):
            result = steps.start(COMMIT)
        assert isinstance(result, str)
        return result

    def test_the_draft_the_tag_and_the_run_are_made_in_that_order(self) -> None:
        # The tag of a candidate starts with the same name, and is not this one.
        self.github.tags["v1.2.3-rc.1"] = OTHER
        self.assertIn("started", self.start())
        self.assertEqual(self.github.made, ["releases", "git/tags", "git/refs"])
        self.assertEqual(self.github.tags["v1.2.3"], COMMIT)
        draft = self.github.releases[0]
        self.assertEqual((draft["draft"], draft["prerelease"]), (True, False))
        self.assertEqual((draft["target_commitish"], draft["body"]), (COMMIT, "The notes.\n"))
        [run] = self.github.started
        self.assertEqual((run[0], run[-1]), ("release.yml", "v1.2.3"))

    def test_a_candidate_is_marked_as_one(self) -> None:
        self.start("1.2.3-rc.1")
        self.assertIs(self.github.releases[0]["prerelease"], True)

    def test_run_again_it_makes_only_what_is_missing(self) -> None:
        self.release(draft=True)
        self.start()
        self.assertEqual(self.github.made, ["git/tags", "git/refs"])
        self.github.runs = [{"html_url": "https://run"}]
        self.assertIn("https://run", self.start())
        self.assertEqual(len(self.github.made), 2)
        self.assertEqual(len(self.github.started), 1)

    def test_nothing_is_made_for_another_commit_or_a_published_release(self) -> None:
        self.assertIn("not a release commit", self.start(None))
        self.release(draft=False)
        self.assertIn("already published", self.start())
        self.assertEqual((self.github.made, self.github.started), ([], []))

    def test_a_release_behind_many_newer_ones_is_found(self) -> None:
        self.release(draft=False)
        self.github.releases[:0] = [{"tag_name": f"v9.0.{n}"} for n in range(steps.PAGE)]
        self.assertIn("already published", self.start())
        self.assertEqual(self.github.made, [])

    def test_a_tag_on_another_commit_stops_it_before_the_draft(self) -> None:
        self.github.tags["v1.2.3"] = OTHER
        with self.assertRaisesRegex(steps.StepError, "never moved"):
            self.start()
        self.assertEqual(self.github.made, [])


class PublishTests(StepsTestCase):
    def publish(self, version: str = VERSION) -> str:
        with mock.patch.object(steps, "run", return_value="") as self.checks:
            result = steps.publish(version, COMMIT)
        assert isinstance(result, str)
        return result

    def test_the_draft_is_checked_published_and_the_docs_deployed(self) -> None:
        self.release(draft=True)
        self.assertIn("docs deployment", self.publish())
        self.assertEqual(self.checks.call_args.args[0][-3:], ["check", VERSION, COMMIT])
        self.assertIs(self.github.releases[0]["draft"], False)
        [run] = self.github.started
        self.assertEqual((run[0], run[-1]), ("docs-pages.yml", "ref=v1.2.3"))

    def test_run_again_it_only_deploys_the_docs(self) -> None:
        self.release(draft=False)
        self.publish()
        self.checks.assert_not_called()
        self.assertEqual(len(self.github.started), 1)

    def test_a_candidate_deploys_the_docs_for_its_notes(self) -> None:
        self.release(draft=True, version="1.2.3-rc.1")
        self.publish("1.2.3-rc.1")
        [run] = self.github.started
        self.assertEqual((run[0], run[-1]), ("docs-pages.yml", "ref=v1.2.3-rc.1"))

    def test_a_failed_check_keeps_the_draft(self) -> None:
        self.release(draft=True)
        with (
            mock.patch.object(steps, "run", side_effect=steps.StepError("bad file")),
            self.assertRaisesRegex(steps.StepError, "bad file"),
        ):
            steps.publish(VERSION, COMMIT)
        self.assertIs(self.github.releases[0]["draft"], True)

    def test_a_missing_or_mutable_release_is_an_error(self) -> None:
        with self.assertRaisesRegex(steps.StepError, "has no release"):
            self.publish()
        self.release(draft=True)
        self.github.immutable = False
        with self.assertRaisesRegex(steps.StepError, "not immutable"):
            self.publish()


class ReportTests(StepsTestCase):
    def report(self, **results: str) -> str:
        jobs = (
            "build",
            "packages",
            "wheel",
            "upload",
            "crates",
            "pypi",
            "pypi-sdk",
            "npm",
            "publish",
        )
        needs = {job: {"result": results.get(job, "success")} for job in jobs}
        result = steps.report(VERSION, COMMIT, "https://run", json.dumps(needs))
        assert isinstance(result, str)
        return result

    def test_the_release_pull_request_gets_the_outcome(self) -> None:
        self.github.pulls = [
            {"number": 8, "head": {"ref": "other"}},
            {"number": 9, "head": {"ref": "release/v1.2.3"}},
        ]
        self.report()
        [(number, text)] = self.github.comments
        self.assertEqual(number, "9")
        self.assertIn("is published", text)

    def test_a_failure_says_what_is_public(self) -> None:
        jobs = ("crates", "pypi", "pypi-sdk", "npm", "publish")
        skipped = dict.fromkeys(jobs, "skipped")
        early = self.report(packages="failure", **skipped)
        self.assertIn("stopped at: packages. Nothing is public.", early)
        crates = self.report(crates="failure", publish="skipped")
        self.assertIn("Some crates may be published", crates)
        self.assertIn("The crates are published", self.report(publish="failure"))
        self.assertEqual(self.github.comments, [])

    def test_the_other_packages_do_not_hold_up_the_release(self) -> None:
        self.assertNotIn("package", self.report())
        failed = self.report(pypi="failure")
        self.assertIn("is published. The Python package `servo-workflow` is not.", failed)
        self.assertNotIn("npm", failed)
        self.assertIn("(https://run)", failed)
        failed = self.report(npm="failure")
        self.assertIn("is published. The npm package `servo-agent-sdk` is not.", failed)
        alone = self.report(crates="cancelled", publish="skipped")
        self.assertIn("The npm package `servo-agent-sdk` is published", alone)


class SkillTests(unittest.TestCase):
    def test_the_skill_has_no_positional_parameters(self) -> None:
        # A skill's `$0` or `$1` is replaced by what the person typed after its name.
        skill = steps.ROOT / ".servo/skills/release/SKILL.md"
        self.assertNotRegex(skill.read_text(encoding="utf-8"), r"\$\{?\d|\$ARGUMENTS")


class CommandTests(unittest.TestCase):
    def test_a_bad_version_and_bad_usage_are_refused(self) -> None:
        with mock.patch("sys.stderr"):
            self.assertEqual(steps.main(["notes", "../x"]), 1)
            with self.assertRaises(SystemExit) as caught:
                steps.main(["begin"])
        self.assertEqual(caught.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
