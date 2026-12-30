"""Posting what a run made, from an artifact that nobody should believe."""

from __future__ import annotations

import contextlib
import io
import json
import os
import shutil
import subprocess
import unittest

from fakes import REPOSITORY, WorkflowTest, git, pull

# isort: split
from common import ActionError

import publish

ISSUE = {"issue": {"number": 9, "user": {"login": "bob"}}}
COMMENTS = "issues/9/comments"
FIRST_PAGE = f"{COMMENTS}?per_page=100&page=1"
ME = "github-actions[bot]"


class PublishTest(WorkflowTest):
    def setUp(self) -> None:
        super().setUp()
        self.artifact = self.top / "artifact"
        self.artifact.mkdir()
        self.server = self.top / "server" / f"{REPOSITORY}.git"
        git(self.top, "clone", "-q", "--bare", str(self.workspace), str(self.server))
        os.environ["GITHUB_SERVER_URL"] = f"file://{self.top}/server"
        self.github.answers.update(
            {
                ("POST", "graphql"): {"data": {"viewer": {"login": ME}}},
                ("GET", FIRST_PAGE): [],
                ("POST", COMMENTS): {"html_url": "https://x/comment"},
                ("POST", "pulls"): {"html_url": "https://x/pull"},
            }
        )
        self.made(b"")
        self.given(folder=str(self.artifact))

    def made(self, patch: bytes, answer: str = "Fixed.", status: str = "completed") -> None:
        (self.artifact / "answer.md").write_text(answer)
        (self.artifact / "changes.patch").write_bytes(patch)
        result = {"version": 1, "status": status, "commit": self.commit}
        (self.artifact / "result.json").write_text(json.dumps(result))

    def change(self, script: str) -> bytes:
        """The patch of what `script` does in a copy of the checkout."""
        copy = self.top / "copy"
        shutil.copytree(self.workspace, copy)
        subprocess.run(["bash", "-ec", script], cwd=copy, check=True)
        git(copy, "add", "-A", "-f")
        patch = subprocess.run(
            ["git", "diff", "--cached", "--binary", "--full-index", "--no-renames", "HEAD"],
            cwd=copy,
            capture_output=True,
            check=True,
        ).stdout
        shutil.rmtree(copy)
        return patch

    def publish(self, kind: str = "pull-request") -> None:
        self.given(**{"as": kind})
        with contextlib.redirect_stdout(io.StringIO()):
            publish.publish()

    def fails(self, why: str, kind: str = "pull-request") -> None:
        with self.assertRaisesRegex(ActionError, why):
            self.publish(kind)
        self.assertEqual(self.github.posted("POST", "pulls"), [])
        self.assertEqual(self.github.posted("POST", COMMENTS), [])

    def test_a_pull_request(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py; echo n > new.txt; rm old.txt"))
        self.given(title="Fix the\ncart")
        self.publish()
        (sent,) = self.github.posted("POST", "pulls")
        self.assertEqual(
            {name: sent[name] for name in ("title", "head", "base", "draft")},
            {"title": "Fix the cart", "head": "servo/77", "base": "main", "draft": True},
        )
        self.assertTrue(sent["body"].startswith("Fixed.\n\n---\nWritten by Servo in [this run]("))
        self.assertEqual(git(self.server, "show", "servo/77:cart.py"), "total = 2")
        self.assertEqual(git(self.server, "rev-parse", "servo/77^"), self.commit)
        self.assertEqual(
            git(self.server, "log", "-1", "--format=%an %s", "servo/77"), f"{ME} Fix the cart"
        )
        self.assertEqual(self.outputs()["url"], "https://x/pull")
        self.assertEqual(git(self.workspace, "status", "--porcelain"), "")

    def test_nothing_changed(self) -> None:
        self.publish()
        self.assertEqual(self.github.posted("POST", "pulls"), [])

    def test_a_branch_that_exists_is_left_alone(self) -> None:
        git(self.server, "branch", "servo/77")
        self.made(self.change("echo 'total = 2' > cart.py"))
        self.fails("servo/77 exists already")
        self.assertEqual(git(self.server, "rev-parse", "servo/77"), self.commit)

    def test_names_that_are_no_branch(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py"))
        for name in ("-f", "a..b", "a:b", "a b", "x.lock", "a//b"):
            with self.subTest(name):
                self.given(branch=name)
                self.fails("is not a name this can use")

    def test_changes_that_are_refused(self) -> None:
        for script, why in (
            ("mkdir -p .github/workflows; echo x > .github/workflows/a.yml", "under .github"),
            ("mkdir .GitHub; mv cart.py .GitHub/cart.py", "under .github"),
            ("ln -s /etc/passwd link", "a symbolic link"),
            ("rm cart.py; ln -s old.txt cart.py", "a symbolic link"),
            ("echo x > .gitmodules", "the submodule"),
            ("mkdir sub; echo x > sub/.gitmodules", "the submodule"),
            (
                "git init -q sub; git -C sub -c user.name=a -c user.email=a@a commit -q"
                " --allow-empty -m x; git add sub",
                "the submodule",
            ),
        ):
            with self.subTest(script):
                self.made(self.change(script))
                self.fails(why)

    def test_a_patch_that_leads_out_of_the_repository(self) -> None:
        patch = self.change("echo x > new.txt").replace(b"new.txt", b"../new.txt")
        self.made(patch)
        self.fails("does not apply")
        self.made(self.change("echo x > new.txt").replace(b"new.txt", b".git/hook"))
        self.fails("does not apply")

    def test_a_patch_for_other_files(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py").replace(b"-total = 1", b"-total = 7"))
        self.fails("does not apply")

    def test_what_a_reviewer_could_miss_comes_first(self) -> None:
        self.made(
            self.change(
                "echo x > run.sh; chmod +x run.sh; echo '* -diff' > .gitattributes;"
                "mkdir docs; echo '* @eve' > docs/CODEOWNERS"
            )
        )
        self.publish()
        (sent,) = self.github.posted("POST", "pulls")
        first = sent["body"].split("Fixed.")[0]
        for part in ("run.sh can now be run", ".gitattributes can hide", "CODEOWNERS decide"):
            self.assertIn(part, first)

    def test_an_artifact_with_something_else(self) -> None:
        (self.artifact / "more").write_text("x")
        self.fails("nothing else")
        (self.artifact / "more").unlink()
        (self.artifact / "answer.md").unlink()
        self.fails("nothing else")
        (self.artifact / "answer.md").symlink_to("/etc/passwd")
        self.fails("not a plain file")
        (self.artifact / "answer.md").unlink()
        with (self.artifact / "answer.md").open("wb") as file:
            file.truncate(publish.FILE_LIMIT + 1)
        self.fails("not a plain file")

    def test_another_commit_and_a_changed_checkout(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py"))
        self.given(commit="3" * 40)
        self.fails("the checkout is at")
        self.given(commit="")
        (self.workspace / "extra.txt").write_text("x")
        self.fails("changes of its own")

    def test_the_base_of_a_pull_request(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py"))
        self.happens("pull_request", {"pull_request": pull(sha=self.commit)})
        self.publish()
        self.assertEqual(self.github.posted("POST", "pulls")[0]["base"], "fix-cart")

    def test_the_base_of_an_issue(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py"))
        self.happens("issues", {**ISSUE, "repository": {"default_branch": "trunk"}})
        self.publish()
        self.assertEqual(self.github.posted("POST", "pulls")[0]["base"], "trunk")

    def test_a_run_that_is_started_again_has_a_branch_of_its_own(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py"))
        self.publish()
        os.environ["GITHUB_RUN_ATTEMPT"] = "2"
        self.publish()
        heads = [entry["head"] for entry in self.github.posted("POST", "pulls")]
        self.assertEqual(heads, ["servo/77", "servo/77-2"])

    def test_from_the_job_that_ran_the_model(self) -> None:
        """The checkout is the model's, so nothing in it counts: not even Git's own objects."""
        git(self.server, "config", "uploadpack.allowAnySHA1InWant", "true")
        self.made(self.change("echo 'total = 2' > cart.py"))
        git(self.workspace, "config", "core.hooksPath", str(self.top))
        (self.workspace / "cart.py").write_text("total = 3\n")
        shutil.rmtree(self.workspace / ".git/objects")
        self.given(own_commit=self.commit)
        self.publish()
        self.assertEqual(git(self.server, "show", "servo/77:cart.py"), "total = 2")
        self.assertEqual(git(self.server, "rev-parse", "servo/77^"), self.commit)

    def test_the_setting_that_keeps_actions_from_opening_one(self) -> None:
        self.made(self.change("echo 'total = 2' > cart.py"))
        self.github.answers["POST", "pulls"] = (
            403,
            {"message": "GitHub Actions is not permitted to create or approve pull requests."},
        )
        with self.assertRaisesRegex(ActionError, "Turn on .* The changes are on the branch"):
            self.publish()

    def test_a_comment(self) -> None:
        self.happens("issues", ISSUE)
        self.publish("comment")
        (sent,) = self.github.posted("POST", COMMENTS)
        self.assertTrue(sent["body"].startswith("Fixed."))
        self.assertTrue(sent["body"].endswith("<!-- servo-action -->\n"))

    def test_a_second_run_changes_its_own_comment(self) -> None:
        self.happens("issues", ISSUE)
        self.github.answers["GET", FIRST_PAGE] = [
            {"id": 1, "user": {"login": "eve"}, "body": "<!-- servo-action -->"},
            {"id": 2, "user": {"login": ME}, "body": "of another tool"},
            {"id": 3, "user": {"login": ME}, "body": "old\n<!-- servo-action -->\n"},
        ]
        self.github.answers["PATCH", "issues/comments/3"] = {"html_url": "https://x/3"}
        self.publish("comment")
        self.assertEqual(self.github.posted("POST", COMMENTS), [])
        self.assertEqual(len(self.github.posted("PATCH", "issues/comments/3")), 1)

    def test_a_comment_without_an_issue(self) -> None:
        self.fails("needs an issue or a pull request", "comment")

    def test_a_missing_permission(self) -> None:
        self.happens("issues", ISSUE)
        self.github.answers["POST", COMMENTS] = (403, {"message": "Resource not accessible"})
        with self.assertRaisesRegex(ActionError, "needs issues: write"):
            self.publish("comment")

    def test_a_run_that_an_outsider_steers(self) -> None:
        self.happens("issues", {"issue": {"number": 9, "user": {"login": "eve"}}})
        self.given(github_token="ghp_stronger")
        self.fails("Only the workflow's own token", "comment")
        self.given(github_token="ghs_job")
        self.publish("comment")
        self.assertEqual(len(self.github.posted("POST", COMMENTS)), 1)

    def test_text_that_would_do_something_on_github(self) -> None:
        text = publish.harmless(
            "@ann &#64;ann #12 GH-12 deadbeefcafe ![a](x) <img src=x> <!-- <details>\u202e"
            " https://github.com/o/r/pull/1 a < b && c"
        )
        for part in (
            "@a",
            "&#",
            "#1",
            "GH-1",
            "deadbeef",
            "![",
            "<i",
            "<!",
            "<d",
            "\u202e",
            "github.com",
        ):
            self.assertNotIn(part, text)
        self.assertIn("a < b && c", text)

    def test_a_long_answer_and_an_open_code_block(self) -> None:
        self.happens("issues", ISSUE)
        self.made(b"", "```\n" + "x" * 100_000, "limit")
        self.publish("comment")
        sent = self.github.posted("POST", COMMENTS)[0]["body"]
        self.assertLess(len(sent), 60_100)
        self.assertIn("the rest is in the artifact)\n```\n\n---\nWritten by Servo", sent)
        self.assertIn("It did not finish: limit.", sent)


if __name__ == "__main__":
    unittest.main()
