use super::*;
use crate::testing::{Fake, World, git};
use serde_json::json;

fn check_of(raw: Value) -> Check {
    super::check(&raw)
}

#[test]
fn a_check_stands_as_github_says() {
    for (raw, stands) in [
        (json!({ "status": "QUEUED" }), Stands::Runs),
        (
            json!({ "status": "COMPLETED", "conclusion": "SUCCESS" }),
            Stands::Passed,
        ),
        (
            json!({ "status": "COMPLETED", "conclusion": "SKIPPED" }),
            Stands::Passed,
        ),
        (
            json!({ "status": "COMPLETED", "conclusion": "NEUTRAL" }),
            Stands::Passed,
        ),
        (
            json!({ "status": "COMPLETED", "conclusion": "TIMED_OUT" }),
            Stands::Failed,
        ),
        (
            json!({ "status": "COMPLETED", "conclusion": "ACTION_REQUIRED" }),
            Stands::Failed,
        ),
        (json!({ "state": "PENDING" }), Stands::Runs),
        (json!({ "state": "ERROR" }), Stands::Failed),
    ] {
        assert_eq!(check_of(raw.clone()).stands, stands, "{raw}");
    }
    let other = check_of(json!({
        "context": "deploy\nnow", "state": "FAILURE", "description": "No room",
        "targetUrl": "javascript:alert(1)",
    }));
    assert_eq!(
        (other.name.as_str(), other.says.as_str()),
        ("deploy now", "No room")
    );
    assert_eq!((other.job, other.url), (None, None));
}

#[test]
fn a_job_that_ran_again_counts_once() {
    let run = |job: Option<u64>, stands| Check {
        name: "tests".to_owned(),
        workflow: None,
        stands,
        job,
        says: String::new(),
        url: None,
    };
    let once = checks_once(vec![
        run(Some(1), Stands::Failed),
        run(Some(2), Stands::Passed),
    ]);
    assert_eq!(once, [run(Some(2), Stands::Passed)]);
    let two = vec![run(None, Stands::Failed), run(None, Stands::Passed)];
    assert_eq!(checks_once(two.clone()), two);

    // Workflows often name their jobs alike, and one of them says nothing of the other.
    let job = |id: u64, workflow: &str, conclusion: &str| {
        check_of(json!({
            "name": "tests", "status": "COMPLETED", "conclusion": conclusion, "databaseId": id,
            "checkSuite": {
                "app": { "slug": "github-actions" },
                "workflowRun": { "event": "push", "workflow": { "name": workflow } },
            },
        }))
    };
    let other = vec![job(1, "Linux", "FAILURE"), job(2, "macOS", "SUCCESS")];
    assert_eq!(checks_once(other.clone()), other);
    let again = checks_once(vec![job(1, "Linux", "FAILURE"), job(2, "Linux", "SUCCESS")]);
    assert_eq!(again, [job(2, "Linux", "SUCCESS")]);
}

#[tokio::test]
async fn it_waits_for_the_first_thing_in_the_way() {
    let world = World::new();
    world.opened(312, "retry");
    type Case = (fn(&mut Fake), Option<&'static str>);
    let cases: [Case; 12] = [
        (|_| {}, None),
        (
            |pull| pull.mergeable = "CONFLICTING",
            Some("merge conflict"),
        ),
        (
            |pull| pull.mergeable = "UNKNOWN",
            Some("GitHub is checking"),
        ),
        (|pull| pull.checks[0].1 = "FAILURE", Some("1 check failed")),
        (|pull| pull.checks[0].1 = "", Some("checks run")),
        (|pull| pull.thread("T", "sam", "?"), Some("1 open comment")),
        (
            |pull| pull.draft = true,
            Some("draft, waits to be marked ready"),
        ),
        (
            |pull| pull.decision = Some("CHANGES_REQUESTED"),
            Some("a review asks for changes"),
        ),
        (
            |pull| pull.decision = Some("REVIEW_REQUIRED"),
            Some("waits for a review"),
        ),
        (
            |pull| pull.status = "BEHIND",
            Some("behind its base branch"),
        ),
        (
            |pull| pull.status = "BLOCKED",
            Some("blocked by a rule of the repository"),
        ),
        (
            |pull| pull.status = "UNSTABLE",
            Some("a check has not passed"),
        ),
    ];
    for (change, waits) in cases {
        world.on_github(312, |pull| {
            *pull = Fake::new(312, "retry");
            change(pull);
        });
        let read = read(&*world.hall, &["retry".to_owned()], &[312]).await;
        let (place, pulls) = read.expect("GitHub answers");
        assert_eq!(
            (place.owner.as_str(), place.method.as_str()),
            ("you", "squash")
        );
        assert_eq!(pulls.len(), 1, "by its branch and by its number");
        assert_eq!(pulls[0].waits_for().as_deref(), waits);
        assert_eq!(pulls[0].is_ready(), waits.is_none());
    }
}

#[tokio::test]
async fn what_was_said_comes_with_who_said_it() {
    let world = World::new();
    world.opened(312, "retry");
    world.on_github(312, |pull| {
        pull.thread("T", "review[bot]", "Look here");
        pull.reviews
            .push(("R".to_owned(), "sam".to_owned(), "Not yet".to_owned()));
        pull.below = vec![310];
    });
    let talk = talk(&*world.hall, 312, true).await.expect("GitHub answers");
    assert_eq!(talk.threads[0].place(), "upload.rs, line 88");
    assert!(talk.threads[0].notes[0].by.is_app);
    assert_eq!(talk.reviews[0].text, "Not yet");
    assert_eq!(talk.below, [310]);
    assert_eq!(talk.commits.len(), 1);
    assert_eq!(
        super::talk(&*world.hall, 1, true).await,
        Err(GitHubProblem::Unreadable)
    );
}

#[tokio::test]
async fn only_a_name_is_asked_about() {
    let world = World::new();
    assert_eq!(can_write(&*world.hall, "sam").await, Ok(true));
    assert_eq!(can_write(&*world.hall, "eve").await, Ok(false));
    assert_eq!(can_write(&*world.hall, "../sam").await, Ok(false));
}

#[test]
fn the_method_is_one_that_the_repository_allows() {
    let of = |offered: &str, allows: [bool; 3]| {
        let data = json!({ "viewer": { "login": "you" }, "repository": {
            "viewerDefaultMergeMethod": offered, "mergeCommitAllowed": allows[0],
            "squashMergeAllowed": allows[1], "rebaseMergeAllowed": allows[2],
        } });
        place(&data).expect("a place").method
    };
    assert_eq!(of("SQUASH", [true, true, true]), "squash");
    assert_eq!(of("MERGE", [false, false, true]), "rebase");
    assert_eq!(of("", [false, false, false]), "merge");
    assert_eq!(place(&json!({})), None);
}

#[test]
fn a_line_draws_as_itself() {
    assert!(!line("a\n b\u{202e}c", 100).contains('\n'));
    assert_eq!(line("abcdef", 4), "abc…");
    assert_eq!(short("0123456789"), "0123456");
    assert_eq!(short("é"), "é");
}

#[tokio::test]
async fn a_list_is_read_to_its_end() {
    let world = World::new();
    world.opened(312, "retry");
    let said = |by: &str| (format!("N_{by}"), by.to_owned(), "Do this".to_owned());
    world.on_github(312, |pull| {
        pull.checks = (0..5)
            .map(|at| {
                (
                    format!("check {at}"),
                    if at == 4 { "FAILURE" } else { "SUCCESS" },
                )
            })
            .collect();
        for at in 0..5 {
            pull.thread(&format!("T_{at}"), "sam", "Rename this.");
        }
        pull.threads[4]
            .3
            .extend(["ann", "bo", "cy", "di"].map(said));
        pull.reviews = vec![said("ann"), said("bo"), said("cy")];
    });
    for at in 0..5 {
        world.commit(
            "retry",
            "b.txt",
            &format!("{at}\n"),
            &format!("Commit {at}"),
        );
    }
    git(&world.project, &["push", "--quiet", "origin", "retry"]);
    // Others have a branch of the same name, and were first.
    let forks = (900..904).map(|number| {
        let mut fork = Fake::new(number, "retry");
        fork.forked = true;
        fork
    });
    world.hall.pulls.lock().unwrap().splice(0..0, forks);

    let branches = ["retry".to_owned()];
    let read = async || {
        let (_, pulls) = read(&*world.hall, &branches, &[]).await.expect("read");
        let pull = pulls.into_iter().find(|pull| pull.number == 312);
        (
            pull.expect("among them"),
            talk(&*world.hall, 312, true).await.expect("read"),
        )
    };
    let at_once = read().await;
    assert_eq!(at_once.0.failed().count(), 1);
    assert_eq!((at_once.0.threads, at_once.0.checks.len()), (5, 5));
    assert_eq!(at_once.1.threads[4].notes.len(), 5);
    assert!(at_once.1.commits.len() >= 5);
    world
        .hall
        .page
        .store(2, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(read().await, at_once);
}

#[test]
fn a_list_that_goes_on_nowhere_is_not_whole() {
    let list = json!({ "nodes": [], "pageInfo": { "hasNextPage": true, "endCursor": null } });
    assert!(next_page(&list, Way::On).is_err());
    assert_eq!(next_page(&list, Way::Back), Ok(None));
}
