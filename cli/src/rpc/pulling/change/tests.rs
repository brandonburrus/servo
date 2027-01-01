use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::redaction::PatternRedactor;
use servo_agent_plugin_sdk::{GitHubRepository, SecretValue};

use super::*;

/// A GitHub with one pull request, which keeps what it was asked to change.
#[derive(Clone, Default)]
struct Hub {
    body: Value,
    /// Whether it is closed, a draft, and merged.
    is: (bool, bool, bool),
    /// What it refuses, by the start of the request.
    refuses: Option<(&'static str, u16, Value)>,
    log: String,
    got: Arc<Mutex<Vec<String>>>,
}

impl Hub {
    fn got(&self) -> Vec<String> {
        std::mem::take(&mut self.got.lock().unwrap())
    }

    fn take(&self, said: String) -> std::result::Result<Value, GitHubRefusal> {
        let refused = self.refuses.clone().filter(|it| said.starts_with(it.0));
        self.got.lock().unwrap().push(said);
        match refused {
            Some((_, status, answer)) => Err(GitHubRefusal::new(
                GitHubProblem::NoSuch,
                Some(status),
                Some(answer),
            )),
            None => Ok(Value::Null),
        }
    }
}

#[async_trait]
impl GitHubReader for Hub {
    async fn repository(&self) -> Option<GitHubRepository> {
        GitHubRepository::new("github.com", "you", "shop")
    }

    async fn get(&self, path: &str) -> std::result::Result<Value, GitHubProblem> {
        Ok(match path {
            "pulls/7" => json!({"node_id": "PR_7", "body": self.body,
                "state": if self.is.0 { "closed" } else { "open" },
                "draft": self.is.1, "merged": self.is.2}),
            "assignees?per_page=100&page=1" => (0..100)
                .map(|at| json!({"login": format!("p{at}")}))
                .collect(),
            "assignees?per_page=100&page=2" => json!([{"login": "sam"}]),
            "labels?per_page=100&page=1" => json!([
                {"name": "good first issue", "color": "00FF00", "description": "Small"},
                {"name": "odd", "color": "red;", "description": null},
            ]),
            "actions/jobs/9" => json!({"steps": [
                {"name": "Set up", "conclusion": "success"},
                {"name": "Run tests", "conclusion": "failure"},
                {"name": "Report", "conclusion": "failure"},
            ]}),
            _ => return Err(GitHubProblem::NoSuch),
        })
    }

    async fn query(&self, _: &str, _: Option<u64>) -> std::result::Result<Value, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }

    async fn job_log(&self, job: u64, most: usize) -> std::result::Result<String, GitHubProblem> {
        match job {
            9 => Ok(self.log[self.log.len().saturating_sub(most)..].to_owned()),
            _ => Err(GitHubProblem::NoSuch),
        }
    }

    async fn owners_writer(&self) -> std::result::Result<Arc<dyn GitHubWriter>, GitHubProblem> {
        Ok(Arc::new(self.clone()))
    }
}

#[async_trait]
impl GitHubWriter for Hub {
    async fn send(
        &self,
        method: GitHubMethod,
        path: &str,
        body: Value,
    ) -> std::result::Result<Value, GitHubRefusal> {
        self.take(format!("{method:?} {path} {body}"))
    }

    async fn mutate(&self, asked: &str, with: Value) -> std::result::Result<Value, GitHubRefusal> {
        let name = asked.split(['{', '(']).nth(2).expect("a mutation");
        self.take(format!("{} {with}", name.trim()))
    }

    async fn password(&self) -> std::result::Result<SecretValue, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }
}

fn hide() -> RedactionBoundary {
    RedactionBoundary::new(Some(Arc::new(PatternRedactor::new())), None)
}

fn seven() -> ChangePull {
    ChangePull::new("/shop".into(), 7)
}

async fn does(hub: &Hub, asked: ChangePull) -> Result<()> {
    Pulling::default().change(hub, &hide(), asked).await
}

#[tokio::test]
async fn each_change_is_one_request() {
    let hub = Hub {
        body: json!("Old\r\ntext"),
        is: (false, true, false),
        ..Hub::default()
    };
    let asked = seven()
        .with_text(Some(NewPullText::new("New", "Old\ntext")))
        .with_state(Some(PullState::Open))
        .with_label(vec!["bug".to_owned()])
        .with_unlabel(vec!["good first/issue".to_owned()])
        .with_ask(vec!["sam".to_owned()])
        .with_unask(vec!["mara".to_owned()]);
    does(&hub, asked).await.expect("done");
    assert_eq!(
        hub.got(),
        [
            r#"Patch pulls/7 {"body":"New"}"#,
            r#"markPullRequestReadyForReview {"id":"PR_7"}"#,
            r#"Post issues/7/labels {"labels":["bug"]}"#,
            "Delete issues/7/labels/good%20first%2Fissue {}",
            r#"Post pulls/7/requested_reviewers {"reviewers":["sam"]}"#,
            r#"Delete pulls/7/requested_reviewers {"reviewers":["mara"]}"#,
        ]
    );
}

#[tokio::test]
async fn it_becomes_a_draft_open_or_closed_with_only_what_that_takes() {
    let close = r#"Patch pulls/7 {"state":"closed"}"#;
    let open = r#"Patch pulls/7 {"state":"open"}"#;
    let draft = r#"convertPullRequestToDraft {"id":"PR_7"}"#;
    let ready = r#"markPullRequestReadyForReview {"id":"PR_7"}"#;
    for (closed, is_draft, to, takes) in [
        (false, false, PullState::Open, vec![]),
        (false, false, PullState::Draft, vec![draft]),
        (false, false, PullState::Closed, vec![close]),
        (false, true, PullState::Open, vec![ready]),
        (false, true, PullState::Draft, vec![]),
        (false, true, PullState::Closed, vec![close]),
        (true, false, PullState::Open, vec![open]),
        (true, false, PullState::Draft, vec![open, draft]),
        (true, true, PullState::Open, vec![open, ready]),
        (true, true, PullState::Draft, vec![open]),
        (true, true, PullState::Closed, vec![]),
    ] {
        let hub = Hub {
            is: (closed, is_draft, false),
            ..Hub::default()
        };
        let asked = seven().with_state(Some(to));
        does(&hub, asked).await.expect("done");
        assert_eq!(hub.got(), takes, "{closed} {is_draft} {to:?}");
    }
    for (is, to) in [
        ((true, false, true), PullState::Open),
        ((false, false, false), PullState::Merged),
    ] {
        let hub = Hub {
            is,
            ..Hub::default()
        };
        let asked = seven().with_state(Some(to));
        let refused = does(&hub, asked).await.expect_err("refused");
        assert_eq!(refused.data.expect("a code").code, ErrorCode::Invalid);
        assert!(hub.got().is_empty());
    }
}

#[tokio::test]
async fn a_text_that_the_owner_did_not_see_whole_is_left_alone() {
    let secret = format!("ghp_{}", "a".repeat(36));
    for (there, code) in [
        ("Another".to_owned(), ErrorCode::Changed),
        (format!("Key {secret}"), ErrorCode::Invalid),
        ("a".repeat(70_000), ErrorCode::Invalid),
        ("left \u{202e}and right".to_owned(), ErrorCode::Invalid),
    ] {
        let was = match code {
            ErrorCode::Changed => "Old".to_owned(),
            _ => text(&hide().redact_text(&there)).text,
        };
        let hub = Hub {
            body: json!(there),
            ..Hub::default()
        };
        let asked = seven().with_text(Some(NewPullText::new("New", was)));
        let refused = does(&hub, asked).await.expect_err("refused");
        assert_eq!(refused.data.expect("a code").code, code);
        assert!(hub.got().is_empty());
    }
    // One without a text has nothing to lose.
    let hub = Hub::default();
    let asked = seven().with_text(Some(NewPullText::new("New", "")));
    does(&hub, asked).await.expect("done");
}

#[tokio::test]
async fn the_reason_of_github_is_told_and_a_label_that_is_gone_is_no_problem() {
    let says = json!({"message": "Validation Failed",
        "errors": ["Review cannot be requested from pull request author."]});
    let hub = Hub {
        refuses: Some(("Post pulls/7", 422, says)),
        ..Hub::default()
    };
    let asked = seven().with_ask(vec!["you".to_owned()]);
    let refused = does(&hub, asked).await.expect_err("refused");
    assert_eq!(
        refused.message,
        "GitHub refused it: Validation Failed: Review cannot be requested from pull request author."
    );
    let hub = Hub {
        refuses: Some((
            "Delete issues",
            404,
            json!({"message": "Label does not exist"}),
        )),
        ..Hub::default()
    };
    let asked = seven().with_unlabel(vec!["bug".to_owned()]);
    does(&hub, asked).await.expect("it is gone");
}

#[tokio::test]
async fn a_change_that_is_refused_halfway_says_what_is_done_and_can_be_asked_again() {
    let asked = || {
        seven()
            .with_text(Some(NewPullText::new("New", "Old")))
            .with_label(vec!["bug".to_owned()])
            .with_ask(vec!["you".to_owned()])
    };
    let hub = |body: &str| Hub {
        body: json!(body),
        refuses: Some(("Post pulls/7", 422, json!({"message": "Not them"}))),
        ..Hub::default()
    };
    let refused = does(&hub("Old"), asked()).await.expect_err("refused");
    assert_eq!(
        refused.message,
        "GitHub refused it: Not them (already done: the description is saved, the labels are added)"
    );
    let again = hub("New");
    let refused = does(&again, asked()).await.expect_err("refused");
    assert_eq!(refused.data.expect("a code").code, ErrorCode::Other);
    assert!(again.got().iter().all(|it| !it.starts_with("Patch")));
}

#[tokio::test]
async fn all_people_and_labels_are_offered() {
    let choices = Pulling::default().choices(&Hub::default(), &hide()).await;
    assert_eq!(choices.people.len(), 101);
    assert_eq!(choices.people.last().map(String::as_str), Some("sam"));
    let [good, odd] = &choices.labels[..] else {
        panic!("{:?}", choices.labels);
    };
    assert_eq!(good.about.as_deref(), Some("Small"));
    assert_eq!(good.color.as_deref(), Some("00FF00"));
    assert_eq!((&odd.color, &odd.about), (&None, &None));
}

#[tokio::test]
async fn a_log_reads_like_a_terminal_and_names_what_failed() {
    let secret = format!("ghp_{}", "b".repeat(36));
    let hub = Hub {
        log: format!(
            "\u{feff}2026-12-30T10:00:00.1234567Z ##[group]Run cargo test\n\
             2026-12-30T10:00:01.1234567Z \u{1b}[31mFAILED\u{1b}[0m {secret}\n\
             2026-12-30T10:00:01.1234567Z ##[endgroup]\n\
             2026-12-30T10:00:02.1234567Z ##[error]Process completed with exit code 101.\n\
             2026-12-30T10:00:03.1234567Z Cleaning up\n"
        ),
        ..Hub::default()
    };
    let asked = |job| ReadCheckLog::new("/shop".into(), job);
    let log = read_log(&hub, &hide(), &asked(9)).await.expect("a log");
    assert_eq!(log.step.as_deref(), Some("Run tests"));
    let lines: Vec<&str> = log.text.lines().collect();
    assert_eq!(lines[0], "Run cargo test");
    assert!(lines[1].starts_with("FAILED ") && !log.text.contains(&secret));
    assert_eq!(lines[2], "Error: Process completed with exit code 101.");
    assert_eq!((log.failed_line, lines[3]), (Some(2), "Cleaning up"));
    assert!(!log.cut);
    let none = read_log(&hub, &hide(), &asked(1)).await;
    let none = none.expect_err("there is none");
    assert_eq!(none.message, "GitHub has no log of this check");

    let long = Hub {
        log: "2026-12-30T10:00:00Z a line\n".repeat(20_000),
        ..Hub::default()
    };
    let log = read_log(&long, &hide(), &asked(9)).await.expect("a log");
    assert!(log.cut && log.text.lines().all(|line| line == "a line"));
}

#[tokio::test]
async fn a_check_is_run_again() {
    let hub = Hub::default();
    let asked = RerunCheck::new("/shop".into(), 9);
    let done = Pulling::default().rerun(&hub, &hide(), &asked).await;
    done.expect("done");
    assert_eq!(hub.got(), ["Post actions/jobs/9/rerun {}"]);
}
