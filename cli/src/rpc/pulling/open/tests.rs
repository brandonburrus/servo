use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::redaction::PatternRedactor;

use super::*;
use std::sync::Arc;

/// A GitHub that has one answer to a query, and `files` changed files.
struct Said {
    query: Result<Value, GitHubProblem>,
    files: u64,
    asked: AtomicUsize,
}

impl Said {
    fn new(query: Value) -> Self {
        Self {
            query: Ok(json!({"data": query})),
            files: 0,
            asked: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl GitHubReader for Said {
    async fn repository(&self) -> Option<GitHubRepository> {
        GitHubRepository::new("github.com", "you", "shop")
    }

    async fn get(&self, path: &str) -> Result<Value, GitHubProblem> {
        if path == "pulls/7/requested_reviewers" {
            return Ok(
                json!({"users": [{"login": "sam", "avatar_url": "https://a/sam"}], "teams": [{"name": "Core"}]}),
            );
        }
        if path == "pulls/7/artifacts?commit_oid=all&per_page=100" {
            let one = |number: u64, kind: &str, at: &str| {
                json!({"number": number, "name": "Load test", "type": kind, "body": "# Fast",
                    "creator": {"login": "github-actions[bot]"}, "updated_by_actor": null,
                    "commit_oid": "c".repeat(40), "created_at": null, "updated_at": at})
            };
            return match self.files {
                // Not everybody has them.
                0 => Err(GitHubProblem::NoSuch),
                _ => Ok(json!([
                    one(1, "generic", "2026-01-05T10:00:00Z"),
                    one(2, "embedded_html", "2026-01-05T11:00:00Z")
                ])),
            };
        }
        let at = path.strip_prefix("pulls/7/files?per_page=100&page=");
        let at: u64 = at.expect("a page of files").parse().expect("a number");
        let files = ((at - 1) * 100..self.files.min(at * 100)).map(|at| match at {
            0 => json!({"filename": "new.rs", "previous_filename": "old.rs", "status": "renamed",
                "additions": 1, "deletions": 0, "patch": "@@ -1 +1,2 @@\n a\n+b"}),
            _ => json!({"filename": format!("{at}.bin"), "status": "added",
                "additions": 0, "deletions": 0}),
        });
        Ok(files.collect())
    }

    async fn query(&self, query: &str, number: Option<u64>) -> Result<Value, GitHubProblem> {
        assert_eq!(query, if number.is_some() { ONE } else { LIST });
        self.asked.fetch_add(1, Ordering::Relaxed);
        tokio::task::yield_now().await;
        self.query.clone()
    }

    async fn face(&self, address: &str, _: usize) -> Result<Vec<u8>, GitHubProblem> {
        assert!(address.starts_with("https://a/"), "{address}");
        Ok(b"GIF89a".to_vec())
    }

    async fn job_log(&self, _: u64, _: usize) -> Result<String, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }
}

fn hide() -> RedactionBoundary {
    RedactionBoundary::new(Some(Arc::new(PatternRedactor::new())), None)
}

/// What a list shows of a pull request with the checks that `checks` holds.
fn found(number: u64, checks: Value) -> Value {
    json!({"number": number, "title": "Retry\nwebhooks", "state": "OPEN", "isDraft": false,
        "isCrossRepository": false, "headRefName": "retry", "headRepositoryOwner": {"login": "you"},
        "baseRefName": "main", "author": {"login": "ana"}, "updatedAt": "2026-01-05T10:00:00Z",
        "totalCommentsCount": 3, "reviewRequests": {"nodes": [{"requestedReviewer": {}},
        {"requestedReviewer": {"login": "sam"}}]},
        "checked": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {
            "totalCount": checks.as_array().map_or(0, Vec::len), "nodes": checks}}}}]}})
}

fn checks() -> Value {
    let run = |name: &str, id: u64, status: &str, conclusion: Value| {
        json!({"__typename": "CheckRun", "name": name, "status": status, "conclusion": conclusion,
            "databaseId": id, "detailsUrl": match id {
                3 => "https://ci.example.com/3".to_owned(),
                _ => format!("https://github.com/you/shop/actions/runs/1/job/{id}"),
            },
            "startedAt": "2026-01-05T09:00:00Z", "completedAt": null})
    };
    json!([
        run("test", 1, "COMPLETED", json!("FAILURE")),
        run("test", 2, "COMPLETED", json!("SUCCESS")),
        run("lint", 3, "IN_PROGRESS", Value::Null),
        run("docs", 4, "COMPLETED", json!("CANCELLED")),
        {"__typename": "StatusContext", "context": "deploy", "state": "SUCCESS",
            "targetUrl": "javascript:alert(1)", "createdAt": "soon"},
    ])
}

fn list_of(pulls: Value, total: u64) -> Value {
    json!({"viewer": {"login": "sam"},
        "repository": {"pullRequests": {"totalCount": total, "nodes": pulls}}})
}

#[tokio::test]
async fn the_open_ones_come_with_how_their_checks_stand() {
    let mut of_a_fork = found(8, json!([]));
    of_a_fork["isDraft"] = json!(true);
    of_a_fork["isCrossRepository"] = json!(true);
    of_a_fork["headRepositoryOwner"] = json!({"login": "kim"});
    of_a_fork["author"] = Value::Null;
    of_a_fork["reviewRequests"] = Value::Null;
    of_a_fork["checked"]["nodes"][0]["commit"]["statusCheckRollup"] = Value::Null;
    let github = Said::new(list_of(json!([found(7, checks()), of_a_fork, null]), 120));
    let said = Pulling::default().open(&github, &hide(), false).await;
    assert_eq!(said.repository.as_deref(), Some("you/shop"));
    assert_eq!((said.why, said.more), (None, true));

    let one = &said.pulls[0];
    assert_eq!((one.number, &*one.title), (7, "Retry webhooks"));
    assert_eq!(one.state, PullState::Open);
    assert_eq!(one.url, "https://github.com/you/shop/pull/7");
    assert_eq!((&*one.branch, &*one.base), ("retry", "main"));
    assert_eq!((one.fork.as_deref(), one.comments), (None, 3));
    assert!(one.asks_me);
    let counted = &one.checks;
    assert_eq!((counted.passed, counted.failed, counted.running), (2, 1, 1));
    let open = counted.open.iter().map(|check| (&*check.name, check.state));
    assert_eq!(
        open.collect::<Vec<_>>(),
        [("docs", CheckState::Failed), ("lint", CheckState::Running)]
    );

    let other = &said.pulls[1];
    assert_eq!(other.state, PullState::Draft);
    assert_eq!(other.fork.as_deref(), Some("kim"));
    assert_eq!((other.author.as_deref(), other.asks_me), (None, false));
    assert_eq!(other.checks, PullChecks::default());
}

fn whole_one() -> Value {
    let review = |id: &str, who: &str, state: &str| {
        json!({"id": id, "state": state, "body": "", "author": {"login": who},
            "submittedAt": format!("2026-01-05T10:0{}:00Z", id.len())})
    };
    let said = |at: &str, body: &str| {
        json!({"author": {"login": "sam"}, "body": body, "createdAt": at,
            "diffHunk": "@@ -1,4 +1,4 @@\n a\n b\n-c\n+d", "pullRequestReview": {"id": "R"}})
    };
    let mut one = found(7, checks());
    let more = json!({
        "headRefOid": "a".repeat(40), "createdAt": "2026-01-04T10:00:00Z",
        "body": format!("ghp_{}\n{}", "a1B2".repeat(9), "é".repeat(TEXT_MOST)),
        "closedAt": null, "mergedBy": null, "mergeable": "CONFLICTING",
        "reviewDecision": "CHANGES_REQUESTED", "additions": 1, "deletions": 2, "changedFiles": 350,
        "labels": {"nodes": [{"name": "bug", "color": "d73a4a"}, {"name": "odd", "color": "red"}]},
        "closingIssuesReferences": {"nodes": [
            {"number": 3, "title": "Lost", "repository": {"name": "shop", "owner": {"login": "you"}}},
            {"number": 4, "title": "Else", "repository": {"name": "api", "owner": {"login": "you"}}}]},
        "latestReviews": {"totalCount": 3, "nodes": [review("RRR", "sam", "COMMENTED"),
            review("RR", "kim", "COMMENTED"), review("RRRR", "you", "PENDING")]},
        "latestOpinionatedReviews": {"nodes": [review("R", "sam", "APPROVED")]},
        "comments": {"totalCount": 101, "nodes": vec![said("2026-01-05T08:00:00Z", "early"); 99]},
        "reviewThreads": {"totalCount": 1, "nodes": [{"id": "T", "isResolved": true,
            "isOutdated": true, "path": "src/a.rs", "line": null, "startLine": null,
            "originalLine": 4, "originalStartLine": 3, "comments": {"totalCount": 2, "nodes":
            [said("2026-01-05T09:00:00Z", "here"), said("2026-01-05T09:01:00Z", "done")]}}]},
        "commits": {"totalCount": 102, "nodes": [
            {"commit": {"oid": "b".repeat(40), "message": "Retry\n\nTwice", "committedDate": "x",
                "author": {"name": "Ana", "user": null}, "statusCheckRollup": {"state": "ERROR"}}},
            {"commit": {"oid": "a".repeat(40), "message": "Fix", "committedDate":
                "2026-01-05T07:00:00Z", "author": {"name": "Ana", "user": {"login": "ana", "avatarUrl": "https://a/ana"}},
                "statusCheckRollup": null}}]},
    });
    let more = more.as_object().expect("an object").clone();
    one.as_object_mut().expect("an object").extend(more);
    json!({"viewer": {"login": "sam"}, "repository": {"pullRequest": one}})
}

#[tokio::test]
async fn one_comes_with_all_that_its_page_shows() {
    let mut github = Said::new(whole_one());
    github.files = 350;
    let pulling = Pulling::default();
    let said = pulling.whole(&github, &hide(), 7, false).await;
    for login in ["sam", "ana"] {
        let face = pulling.faces.get(&github, login).await;
        assert_eq!(face.media_type.as_deref(), Some("image/gif"), "{login}");
    }
    assert_eq!((said.why, &said.reason), (None, &None));
    let pull = said.pull.expect("there is one");
    assert_eq!(pull.summary.number, 7);

    assert!(
        !pull.text.text.contains("ghp_"),
        "{}",
        &pull.text.text[..80]
    );
    assert!(pull.text.cut);
    assert!((TEXT_MOST - 1..=TEXT_MOST).contains(&pull.text.text.len()));
    let colors = pull.labels.iter().map(|label| label.color.as_deref());
    assert_eq!(colors.collect::<Vec<_>>(), [Some("d73a4a"), None]);
    let closes = pull
        .closes
        .iter()
        .map(|one| (&*one.url, one.repository.as_deref()));
    assert_eq!(
        closes.collect::<Vec<_>>(),
        [
            ("https://github.com/you/shop/issues/3", None),
            ("https://github.com/you/api/issues/4", Some("you/api")),
        ]
    );
    assert_eq!(pull.conflicts, Some(true));
    assert_eq!(pull.review, Some(ReviewState::ChangesRequested));
    assert_eq!(pull.asked, ["sam", "Core"]);

    assert_eq!(pull.checks.len(), 4);
    let jobs = pull.checks.iter().map(|check| check.job);
    assert_eq!(jobs.collect::<Vec<_>>(), [Some(2), None, Some(4), None]);
    let [page, load] = &pull.artifacts[..] else {
        panic!("{:?}", pull.artifacts);
    };
    assert_eq!((page.page, &*page.text.text), (true, ""));
    assert_eq!((load.page, &*load.text.text), (false, "# Fast"));
    assert_eq!(load.author.as_deref(), Some("github-actions"));
    let deploy = &pull.checks[3];
    // An address that an app must not open, and a time that is none.
    assert_eq!((&deploy.url, &deploy.started_at), (&None, &None));
    let reviews = pull
        .reviews
        .iter()
        .map(|one| (one.author.as_deref(), one.state));
    assert_eq!(
        reviews.collect::<Vec<_>>(),
        [
            (Some("sam"), ReviewState::Approved),
            (Some("kim"), ReviewState::Commented)
        ]
    );

    assert_eq!(pull.comments.len(), COMMENTS_MOST);
    let [.., here, done] = &pull.comments[..] else {
        panic!("two are on the code");
    };
    assert_eq!((&*here.text.text, &*done.text.text), ("here", "done"));
    let place = done.place.as_ref().expect("it is on the code");
    assert_eq!((place.start, place.end), (Some(3), Some(4)));
    assert_eq!(place.code, " b\n-c\n+d");
    assert!(place.outdated && place.resolved);

    let by = pull
        .commits
        .iter()
        .map(|one| (one.author.as_deref(), one.checks, one.at.is_some()));
    assert_eq!(
        by.collect::<Vec<_>>(),
        [
            (Some("Ana"), Some(CheckState::Failed), false),
            (Some("ana"), None, true)
        ]
    );

    assert_eq!(pull.files.len(), 300);
    assert_eq!(pull.files[0].from.as_deref(), Some("old.rs"));
    assert_eq!(pull.files[0].state, PullFileState::Renamed);
    let patch = pull.files[0].patch.as_ref().expect("it is text");
    assert_eq!(patch.text, "@@ -1 +1,2 @@\n a\n+b");
    assert_eq!(pull.files[1].patch, None);
    let left = pull.left_out;
    // Two comments that GitHub did not give, and one that is too old to be among a hundred.
    assert_eq!((left.checks, left.reviews, left.comments), (0, 0, 3));
    assert_eq!((left.commits, left.files), (100, 50));
}

#[tokio::test]
async fn why_there_is_none_is_said() {
    let gone = Said::new(json!({"viewer": null, "repository": {"pullRequest": null}}));
    let said = Pulling::default().whole(&gone, &hide(), 7, false).await;
    assert_eq!((said.why, said.pull), (Some(NoPulls::NotVisible), None));
    let mut slow = Said::new(Value::Null);
    slow.query = Err(GitHubProblem::TimedOut);
    let pulling = Pulling::default();
    let said = pulling.open(&slow, &hide(), false).await;
    assert_eq!(said.why, Some(NoPulls::Failed));
    assert_eq!(said.reason.as_deref(), Some("GitHub didn't answer in time"));
    let odd = Said::new(json!({"repository": {"pullRequests": 3}}));
    let said = Pulling::default().open(&odd, &hide(), false).await;
    assert_eq!(said.why, Some(NoPulls::Failed));
}

#[tokio::test(start_paused = true)]
async fn an_answer_lasts_a_minute_unless_a_new_one_is_wanted() {
    let github = Said::new(list_of(json!([]), 0));
    let pulling = Pulling::default();
    let hide = hide();
    let asked = || github.asked.load(Ordering::Relaxed);
    pulling.open(&github, &hide, false).await;
    tokio::time::advance(FRESH - Duration::from_secs(1)).await;
    pulling.open(&github, &hide, false).await;
    assert_eq!(asked(), 1);
    tokio::time::advance(Duration::from_millis(1)).await;
    pulling.open(&github, &hide, true).await;
    assert_eq!(asked(), 2);
    // Two that want a new one at once share it.
    tokio::time::advance(Duration::from_millis(1)).await;
    tokio::join!(
        pulling.open(&github, &hide, true),
        pulling.open(&github, &hide, true)
    );
    assert_eq!(asked(), 3);
    tokio::time::advance(FRESH).await;
    pulling.open(&github, &hide, false).await;
    assert_eq!(asked(), 4);
    pulling.forget();
    pulling.open(&github, &hide, false).await;
    assert_eq!(asked(), 5);
}
