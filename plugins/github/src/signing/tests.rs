use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::{Page, PageAct};

use super::*;
use crate::account::tests::{CODE, Safe, TOKENS, account};
use crate::api::tests::{Got, Says, Server, json_of};

/// A page whose owner chooses the row that `takes` names, `Esc` for one that starts with it,
/// and otherwise waits.
#[derive(Default)]
pub(crate) struct Up {
    pub(crate) takes: Mutex<Vec<&'static str>>,
    pub(crate) asked: Mutex<Vec<PageQuestion>>,
}

impl Up {
    pub(crate) fn taking(rows: &[&'static str]) -> Arc<Self> {
        let takes = Mutex::new(rows.iter().rev().copied().collect());
        Arc::new(Self {
            takes,
            asked: Mutex::default(),
        })
    }

    /// Every question that was asked, as it is read.
    pub(crate) fn read(&self) -> Vec<String> {
        self.asked.lock().unwrap().iter().map(read).collect()
    }
}

/// `question`, line by line.
pub(crate) fn read(question: &PageQuestion) -> String {
    let words = |spans: &[PromptAdornmentSpan]| -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    };
    let mut lines = vec![question.title.clone()];
    lines.extend(question.text.iter().map(|part| match part {
        PagePart::Spans { spans } => words(spans),
        PagePart::Text { text, .. } => text.clone(),
        other => format!("{other:?}"),
    }));
    if let Some(code) = &question.code {
        lines.push(format!("[{}]", code.text));
    }
    for choice in &question.choices {
        let opens = choice.opens.iter().map(|url| format!(" -> {url}"));
        lines.push(format!("> {}{}", choice.label, opens.collect::<String>()));
    }
    if !question.waits.is_empty() {
        lines.push(words(&question.waits));
    }
    lines.join("\n")
}

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        None
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        let row = |wanted: &str| {
            let mut rows = question.choices.iter();
            rows.position(|choice| choice.label == wanted)
        };
        let answer = {
            let mut takes = self.takes.lock().unwrap();
            let answer = match takes.last() {
                Some(&"Esc") => Some(None),
                Some(wanted) => row(wanted).map(|row| Some(PageAnswer::Chosen(row))),
                None => None,
            };
            if answer.is_some() {
                takes.pop();
            }
            answer
        };
        self.asked.lock().unwrap().push(question);
        match answer {
            Some(answer) => answer,
            None => std::future::pending().await,
        }
    }

    fn show(&self, _: Page) {}

    fn say(&self, _: &str) {}
}

/// A GitHub that signs in whoever asks, once `refuses` are used up, and where the app is
/// installed for `you/shop` once `is_chosen`.
pub(crate) async fn github(refuses: usize, is_chosen: Arc<AtomicBool>) -> Server {
    let asked = AtomicUsize::new(0);
    Server::start(move |got: &Got| -> Says {
        let path = got.line.split(' ').nth(1).expect("a path");
        match path.split('?').next().expect("a path") {
            "/login/device/code" => json_of(CODE),
            "/login/oauth/access_token" => match asked.fetch_add(1, Ordering::Relaxed) < refuses {
                true => json_of(r#"{"error":"expired_token"}"#),
                false => json_of(TOKENS),
            },
            "/user" => json_of(r#"{"login":"you","id":1}"#),
            "/user/installations" => {
                let one = json!({ "id": 7, "account": { "login": "you" }, "suspended_at": null,
                    "permissions": { "contents": "write", "pull_requests": "write" } });
                let chosen = is_chosen.load(Ordering::Relaxed);
                let all: Vec<_> = chosen.then_some(one).into_iter().collect();
                json_of(&json!({ "installations": all }).to_string())
            }
            "/user/installations/7/repositories" => json_of(
                r#"{"repositories":[{"full_name":"you/shop","permissions":{"push":true}}]}"#,
            ),
            _ => (404, String::new(), String::new()),
        }
    })
    .await
}

pub(crate) fn shop() -> Repository {
    Repository::on_github("you/shop").expect("a repository")
}

#[tokio::test]
async fn a_code_that_ran_out_is_followed_by_another() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(1, Arc::default()).await;
    let account = account(&Arc::default(), &server, home.path());
    let page = Up::taking(&["Get a new code"]);
    let login = enter(&account, &*page).await;
    assert_eq!(login.as_deref(), Some("you"));
    let asked = page.read();
    let code = "Sign in to GitHub\nEnter this code on github.com/login/device:\n[WDJB-MJHT]\n\
                > Open the page -> https://github.com/login/device\n> Cancel\n\
                ◔ Waiting for GitHub… the code works for 15 minutes";
    assert_eq!(
        asked.iter().filter(|it| *it == code).count(),
        2,
        "{asked:?}"
    );
    let late = "Sign in to GitHub\n▲ The code ran out before it was entered\n\
                > Get a new code\n> Cancel";
    assert!(asked.iter().any(|it| it == late), "{asked:?}");
}

#[tokio::test]
async fn whoever_cancels_is_not_signed_in() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(1, Arc::default()).await;
    let safe: Arc<Safe> = Arc::default();
    let account = account(&safe, &server, home.path());
    for leaves in ["Cancel", "Esc"] {
        let page = Up::taking(&[leaves]);
        assert_eq!(enter(&account, &*page).await, None);
    }
    assert_eq!(account.login().await, None);
}

#[test]
fn each_failure_is_said_in_words() {
    for (problem, says) in [
        (SignInProblem::Denied, "The sign-in was refused on GitHub"),
        (SignInProblem::Unreachable, "GitHub can't be reached"),
        (
            SignInProblem::NoStore("the keychain is locked".to_owned()),
            "The sign-in can't be kept: the keychain is locked",
        ),
    ] {
        let read = read(&failed(&problem));
        assert!(read.contains(says), "{read}");
    }
}

#[tokio::test]
async fn it_goes_on_by_itself_once_the_repository_is_chosen() {
    let home = tempfile::tempdir().expect("a folder");
    let is_chosen: Arc<AtomicBool> = Arc::default();
    let server = github(0, Arc::clone(&is_chosen)).await;
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(None);
    let account = account(&safe, &server, home.path());
    let reach = Reach::default();
    let page = Up::taking(&[]);
    let shop = shop();
    let goes_on = choose(&account, "you", &reach, &shop, &*page);
    let chooses = async {
        while page.asked.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        is_chosen.store(true, Ordering::Relaxed);
    };
    let (went_on, ()) = tokio::join!(goes_on, chooses);
    assert!(went_on);
    let asked = page.read();
    assert_eq!(
        asked,
        [
            "Sign in to GitHub\n✓ Signed in as @you\n\n▲ Servo can't reach you/shop yet\n\
          Choose it on GitHub.\n> Choose repositories on GitHub -> \
          https://github.com/apps/servo-test/installations/new\n> Go on without it\n\
          ◔ Waiting for you/shop…"
        ]
    );
    // It is not asked again for one that is reached.
    let page = Up::taking(&[]);
    assert!(choose(&account, "you", &reach, &shop, &*page).await);
    assert!(page.read().is_empty());
}

#[tokio::test]
async fn an_owner_can_go_on_without_the_repository_or_leave() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(0, Arc::default()).await;
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(None);
    let account = account(&safe, &server, home.path());
    let theirs = Repository::on_github("acme/shop").expect("a repository");
    for (takes, goes_on) in [("Go on without it", true), ("Esc", false)] {
        let page = Up::taking(&[takes]);
        let went_on = choose(&account, "you", &Reach::default(), &theirs, &*page).await;
        assert_eq!(went_on, goes_on);
        let asked = page.read();
        assert!(
            asked[0].contains("or ask an owner of acme to."),
            "{asked:?}"
        );
    }
}

#[test]
fn the_page_says_who_is_signed_in_and_how_far_that_reaches() {
    let some = |login: &str| Some(login.to_owned());
    let says = |login, gh, repository| {
        let standing = Standing {
            login,
            gh,
            repository,
        };
        read(&PageQuestion::new("").with_text(standing.says()))
    };
    assert_eq!(says(None, None, None), "\nSigned in as   nobody");
    assert_eq!(
        says(None, some("you"), Some((shop(), None))),
        "\nSigned in as   @you, with gh\nRepository     you/shop"
    );
    assert_eq!(
        says(None, some(""), None),
        "\nSigned in as   signed in, with gh"
    );
    assert_eq!(
        says(some("you"), some("me"), Some((shop(), Some(true)))),
        "\nSigned in as   @you, with Servo's sign-in\n\
         Repository     you/shop  ✓ can read, push and merge\n\
         gh             signed in as @me"
    );
    assert_eq!(
        says(some("you"), some(""), Some((shop(), Some(false)))),
        "\nSigned in as   @you, with Servo's sign-in\n\
         Repository     you/shop  ▲ not chosen for Servo yet\n\
         gh             signed in"
    );
    assert!(says(some("you"), None, None).ends_with("gh             not signed in"));
}

#[test]
fn accounts_and_repositories_lead_to_github() {
    let user = user("you");
    assert_eq!(user.link.as_deref(), Some("https://github.com/you"));
    assert_eq!(user.role, Role::Accent);
    let place = place(&shop());
    assert_eq!(place.link.as_deref(), Some("https://github.com/you/shop"));
}
