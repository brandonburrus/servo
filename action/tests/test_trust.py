"""Who can start a run, for each event that the action knows."""

from __future__ import annotations

import os
import unittest

from fakes import REPOSITORY, WorkflowTest, pull

# isort: split
from common import GitHub
from trust import judge


class TrustTest(WorkflowTest):
    def verdict(self, commit: str = ""):
        import common

        return judge(GitHub("t", REPOSITORY), common.event(), commit or self.commit)

    def refused(self, why: str) -> None:
        verdict = self.verdict()
        self.assertFalse(verdict.trusted)
        self.assertIn(why, verdict.reason)

    def test_an_event_that_only_a_writer_starts(self) -> None:
        for name in (
            "push",
            "schedule",
            "workflow_dispatch",
            "repository_dispatch",
            "release",
        ):
            with self.subTest(name):
                self.happens(name, {}, actor="nobody")
                self.assertTrue(self.verdict().trusted)

    def test_an_event_with_the_repositorys_rights_for_anyone(self) -> None:
        for name in ("pull_request_target", "workflow_run", "fork", ""):
            with self.subTest(name):
                self.happens(name, {"pull_request": pull(sha=self.commit)})
                self.refused("for anyone")

    def test_another_commit_than_the_events(self) -> None:
        verdict = self.verdict("1" * 40)
        self.assertFalse(verdict.trusted)
        self.assertIn("not the event's own", verdict.reason)

    def test_a_pull_request_of_a_member(self) -> None:
        self.happens("pull_request", {"pull_request": pull(sha=self.commit)})
        os.environ["GITHUB_SHA"] = "2" * 40
        self.assertTrue(self.verdict().trusted)

    def test_a_pull_request_from_a_fork(self) -> None:
        for source in ("eve/shop", None):
            with self.subTest(source):
                self.happens("pull_request", {"pull_request": pull(source, sha=self.commit)})
                self.refused("from a fork")

    def test_an_outsiders_pull_request_on_a_branch_here(self) -> None:
        for author in ("eve", "dependabot[bot]", "stranger"):
            with self.subTest(author):
                self.happens("pull_request", {"pull_request": pull(author=author)})
                self.refused(f"@{author} cannot write")

    def test_a_run_that_an_outsider_starts_again(self) -> None:
        self.happens("pull_request", {"pull_request": pull()})
        os.environ["GITHUB_TRIGGERING_ACTOR"] = "eve"
        self.refused("@eve")

    def test_an_issue_that_a_member_labels(self) -> None:
        self.happens("issues", {"issue": {"number": 1, "user": {"login": "eve"}}})
        self.refused("@eve")
        self.happens("issues", {"issue": {"number": 1, "user": {"login": "bob"}}})
        self.assertTrue(self.verdict().trusted)

    def test_a_members_comment_on_what_an_outsider_wrote(self) -> None:
        for name, about in (("issue_comment", "issue"), ("discussion_comment", "discussion")):
            with self.subTest(name):
                self.happens(
                    name,
                    {
                        about: {"number": 1, "user": {"login": "eve"}},
                        "comment": {"user": {"login": "ann"}},
                    },
                )
                self.refused("@eve")

    def test_a_comment_on_a_pull_request(self) -> None:
        happened = {
            "issue": {"number": 5, "user": {"login": "bob"}, "pull_request": {"url": "x"}},
            "comment": {"user": {"login": "ann"}},
        }
        self.happens("issue_comment", happened)
        self.refused("could not be read")
        self.github.answers["GET", "pulls/5"] = pull("eve/shop")
        self.refused("from a fork")
        self.github.answers["GET", "pulls/5"] = pull(sha=self.commit)
        self.assertTrue(self.verdict().trusted)

    def test_a_review_by_an_outsider(self) -> None:
        self.happens(
            "pull_request_review",
            {"pull_request": pull(sha=self.commit), "review": {"user": {"login": "eve"}}},
        )
        self.refused("@eve")

    def test_a_deleted_account_and_a_name_that_is_a_path(self) -> None:
        for user in (None, {"login": "ann/permission?x="}):
            with self.subTest(user):
                self.happens("issues", {"issue": {"number": 1, "user": user}})
                self.assertFalse(self.verdict().trusted)

    def test_no_answer_is_a_no(self) -> None:
        self.github.answers["GET", "collaborators/ann/permission"] = (500, {})
        self.happens("issues", {"issue": {"number": 1, "user": {"login": "bob"}}})
        self.refused("@ann")


if __name__ == "__main__":
    unittest.main()
