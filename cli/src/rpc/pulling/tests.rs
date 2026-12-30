use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::*;

/// A GitHub that has `said` to say about the pull requests of `you/shop`.
struct Said {
    said: std::result::Result<Value, GitHubProblem>,
    asked: AtomicUsize,
}

impl Said {
    fn new(said: std::result::Result<Value, GitHubProblem>) -> Self {
        Self {
            said,
            asked: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl GitHubReader for Said {
    async fn repository(&self) -> Option<GitHubRepository> {
        GitHubRepository::new("github.com", "you", "shop")
    }

    async fn get(&self, path: &str) -> std::result::Result<Value, GitHubProblem> {
        assert!(path.starts_with("pulls?"), "{path}");
        self.asked.fetch_add(1, Ordering::Relaxed);
        tokio::task::yield_now().await;
        self.said.clone()
    }

    async fn query(&self, _: &str, _: Option<u64>) -> std::result::Result<Value, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }

    async fn job_log(&self, _: u64, _: usize) -> std::result::Result<String, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }
}

fn pull(branch: &str, number: u64, state: &str, draft: bool, merged: bool) -> Value {
    let merged = merged.then_some("2026-01-05T10:00:00Z");
    json!({"number": number, "title": "A  title\u{1b}[31m\nof two lines", "state": state,
        "draft": draft, "merged_at": merged, "head": {"ref": branch, "repo": {"id": 1}},
        "base": {"ref": "main", "repo": {"id": 1}}})
}

#[tokio::test]
async fn each_branch_has_its_newest_pull_request() {
    let mut of_a_fork = pull("ready", 12, "open", false, false);
    of_a_fork["head"]["repo"]["id"] = json!(2);
    let mut of_one_that_is_gone = pull("ready", 13, "open", false, false);
    of_one_that_is_gone["head"]["repo"] = Value::Null;
    let github = Said::new(Ok(json!([
        of_a_fork,
        of_one_that_is_gone,
        pull("again", 3, "closed", false, false),
        pull("again", 9, "open", true, false),
        pull("done", 4, "closed", false, true),
        pull("left", 5, "closed", true, false),
        pull("ready", 6, "open", false, false),
    ])));
    let said = Pulling::default().of(&github, false).await;
    assert_eq!(said.repository.as_deref(), Some("you/shop"));
    assert_eq!(said.why, None);
    let pulls = said
        .pulls
        .iter()
        .map(|pull| (&*pull.branch, pull.number, pull.state));
    assert_eq!(
        pulls.collect::<Vec<_>>(),
        [
            ("again", 9, PullState::Draft),
            ("done", 4, PullState::Merged),
            ("left", 5, PullState::Closed),
            ("ready", 6, PullState::Open),
        ]
    );
    assert_eq!(said.pulls[0].title, "A title of two lines");
    assert_eq!(said.pulls[0].url, "https://github.com/you/shop/pull/9");
}

#[tokio::test(start_paused = true)]
async fn github_is_asked_again_once_the_answer_is_old() {
    let github = Said::new(Ok(json!([])));
    let pulling = Pulling::default();
    // Those that come together wait for one answer.
    tokio::join!(pulling.of(&github, false), pulling.of(&github, false));
    tokio::time::advance(FRESH - Duration::from_secs(1)).await;
    pulling.of(&github, false).await;
    assert_eq!(github.asked.load(Ordering::Relaxed), 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    pulling.of(&github, false).await;
    assert_eq!(github.asked.load(Ordering::Relaxed), 2);
    // A turn that is over may have opened one.
    tokio::time::advance(Duration::from_secs(1)).await;
    pulling.of(&github, true).await;
    assert_eq!(github.asked.load(Ordering::Relaxed), 3);
}

#[tokio::test(start_paused = true)]
async fn why_there_are_none_is_said_and_soon_asked_again() {
    for (problem, why, reason) in [
        (GitHubProblem::NoSuch, NoPulls::NotVisible, None),
        (GitHubProblem::NotInstalled, NoPulls::SignedOut, None),
        (
            GitHubProblem::NotSignedIn("github.com".to_owned()),
            NoPulls::SignedOut,
            None,
        ),
        (
            GitHubProblem::TimedOut,
            NoPulls::Failed,
            Some("GitHub didn't answer in time"),
        ),
    ] {
        let github = Said::new(Err(problem));
        let pulling = Pulling::default();
        let said = pulling.of(&github, false).await;
        assert_eq!((said.why, said.reason.as_deref()), (Some(why), reason));
        assert_eq!(said.pulls, []);
        tokio::time::advance(FAILED).await;
        pulling.of(&github, false).await;
        assert_eq!(github.asked.load(Ordering::Relaxed), 2);
    }
    let odd = Said::new(Ok(json!({"message": "something else"})));
    let said = Pulling::default().of(&odd, false).await;
    assert_eq!(said.why, Some(NoPulls::Failed));
}
