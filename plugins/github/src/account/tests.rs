use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{SecretEntry, SecretsSlot};

use super::*;
use crate::api::tests::{Got, Says, Server, json_of};

const SERVO: Client = Client {
    id: "Iv23test",
    slug: "servo-test",
};

/// A secret store in memory.
#[derive(Debug, Default)]
pub(crate) struct Safe {
    kept: Mutex<BTreeMap<String, String>>,
    /// Whether it refuses everything.
    is_locked: bool,
    /// Whether it gives what it has, and takes nothing.
    is_read_only: bool,
}

impl Safe {
    fn locked(&self) -> servo_agent_plugin_sdk::Result<()> {
        match self.is_locked {
            true => Err(servo_agent_plugin_sdk::Error::Secret {
                problem: "the keychain is locked".to_owned(),
                hint: "unlock it".to_owned(),
            }),
            false => Ok(()),
        }
    }

    pub(crate) fn sign_in(&self, until: Option<u64>) {
        let kept = json!({"login": "you", "access": "ghu_old", "until": until,
            "refresh": "ghr_old"});
        let mut all = self.kept.lock().expect("a lock");
        all.insert(SECRET.to_owned(), kept.to_string());
    }

    fn holds(&self) -> Option<Value> {
        let kept = self.kept.lock().expect("a lock");
        let kept = kept.get(SECRET)?;
        Some(serde_json::from_str(kept).expect("JSON"))
    }
}

impl SecretStore for Safe {
    fn id(&self) -> &str {
        "safe"
    }

    fn get(&self, name: &str) -> servo_agent_plugin_sdk::Result<Option<SecretValue>> {
        self.locked()?;
        let kept = self.kept.lock().expect("a lock");
        Ok(kept.get(name).map(SecretValue::new))
    }

    fn set(&self, name: &str, value: &SecretValue) -> servo_agent_plugin_sdk::Result<()> {
        self.locked()?;
        if self.is_read_only {
            return Err(servo_agent_plugin_sdk::Error::Secret {
                problem: "the keychain takes nothing".to_owned(),
                hint: "allow it".to_owned(),
            });
        }
        let value = value.expose_secret().to_owned();
        let mut kept = self.kept.lock().expect("a lock");
        kept.insert(name.to_owned(), value);
        Ok(())
    }

    fn remove(&self, name: &str) -> servo_agent_plugin_sdk::Result<bool> {
        self.locked()?;
        let mut kept = self.kept.lock().expect("a lock");
        Ok(kept.remove(name).is_some())
    }

    fn list(&self) -> servo_agent_plugin_sdk::Result<Vec<SecretEntry>> {
        Ok(Vec::new())
    }
}

/// The account that `safe` keeps, at the GitHub that `server` is.
pub(crate) fn account(safe: &Arc<Safe>, server: &Server, home: &Path) -> Account {
    let slot = SecretsSlot::new();
    let store: Arc<dyn SecretStore> = safe.clone();
    slot.provide(Some(store));
    // No test runs the `gh` of whoever runs it.
    let gh = Gh::at(home.join("no-gh"));
    Account::at(slot.handle(), Some(home), SERVO, server.api(), gh)
}

pub(crate) const CODE: &str = r#"{"device_code":"dc","user_code":"WDJB-MJHT","expires_in":900,"interval":1,
    "verification_uri":"https://github.com/login/device"}"#;
pub(crate) const TOKENS: &str = r#"{"access_token":"ghu_new","expires_in":28800,"refresh_token":"ghr_new",
    "refresh_token_expires_in":15897600,"scope":"","token_type":"bearer"}"#;

/// A GitHub where the question about the token is answered with each of `answers` in turn.
async fn github(answers: &'static [&'static str]) -> Server {
    let asked = AtomicUsize::new(0);
    Server::start(move |got: &Got| -> Says {
        let path = got.line.split(' ').nth(1).expect("a path");
        match path {
            "/login/device/code" => json_of(CODE),
            "/login/oauth/access_token" => {
                let at = asked.fetch_add(1, Ordering::Relaxed);
                json_of(answers[at.min(answers.len() - 1)])
            }
            "/user" => json_of(r#"{"login":"octo-cat","id":1}"#),
            _ => (404, String::new(), String::new()),
        }
    })
    .await
}

#[tokio::test]
async fn a_code_that_is_entered_signs_the_owner_in() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(&[r#"{"error":"authorization_pending"}"#, TOKENS]).await;
    let safe = Arc::default();
    let account = account(&safe, &server, home.path());
    let entering = account.begin().await.expect("a code");
    assert_eq!(entering.code, "WDJB-MJHT");
    assert_eq!(entering.url, "https://github.com/login/device");
    assert_eq!(format!("{entering:?}"), "Entering { .. }");
    assert!(safe.holds().is_none(), "nothing is kept yet");
    assert_eq!(account.finish(entering).await.as_deref(), Ok("octo-cat"));

    let kept = safe.holds().expect("it is kept");
    assert_eq!(kept["login"], "octo-cat");
    assert_eq!(kept["access"], "ghu_new");
    assert_eq!(kept["refresh"], "ghr_new");
    let lasts = kept["until"].as_u64().expect("an end") - now();
    assert!((28_700..=28_800).contains(&lasts), "{lasts}");
    let via = account.via(home.path()).await;
    assert_eq!(via, Via::Servo("octo-cat".to_owned()));

    let got = server.got();
    assert_eq!(got[0].body, "client_id=Iv23test");
    let form = "client_id=Iv23test&device_code=dc&\
                grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code";
    assert_eq!(got[1].body, form);
    assert!(got.iter().all(|got| !got.line.contains("ghu_")), "{got:?}");

    account.sign_out().await.expect("it is forgotten");
    assert!(safe.holds().is_none());
}

#[tokio::test]
async fn a_sign_in_that_fails_says_why_and_keeps_nothing() {
    let home = tempfile::tempdir().expect("a folder");
    for (answer, problem) in [
        (&[r#"{"error":"access_denied"}"#], SignInProblem::Denied),
        (&[r#"{"error":"expired_token"}"#], SignInProblem::Expired),
        (
            &[r#"{"error":"device_flow_disabled"}"#],
            SignInProblem::Unreachable,
        ),
        (&["{}"], SignInProblem::Unreachable),
    ] {
        let server = github(answer).await;
        let safe = Arc::default();
        let account = account(&safe, &server, home.path());
        let entering = account.begin().await.expect("a code");
        assert_eq!(account.finish(entering).await, Err(problem));
        assert!(safe.holds().is_none());
    }
}

#[tokio::test]
async fn a_code_ends_when_github_says_and_is_only_for_githubs_page() {
    let home = tempfile::tempdir().expect("a folder");
    let short = CODE.replace("900", "2");
    let server = Server::start(move |got| match got.line.contains("device") {
        true => json_of(&short),
        false => json_of(r#"{"error":"authorization_pending"}"#),
    })
    .await;
    let account = account(&Arc::default(), &server, home.path());
    let entering = account.begin().await.expect("a code");
    assert_eq!(account.finish(entering).await, Err(SignInProblem::Expired));

    for odd in [
        CODE.replace("https://github.com", "https://github.example"),
        CODE.replace("WDJB-MJHT", "a\\u001b[31m"),
    ] {
        let server = Server::start(move |_| json_of(&odd)).await;
        let account = self::account(&Arc::default(), &server, home.path());
        let refused = account.begin().await.expect_err("it is refused");
        assert_eq!(refused, SignInProblem::Unreachable);
    }
}

/// No code is asked for when what it leads to could not be kept.
#[tokio::test]
async fn without_a_keychain_there_is_no_sign_in() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(&[TOKENS]).await;
    let safe = Arc::new(Safe {
        is_locked: true,
        ..Safe::default()
    });
    let refused = account(&safe, &server, home.path()).begin().await;
    let refused = refused.expect_err("it is refused").to_string();
    assert!(refused.contains("the keychain is locked"), "{refused}");

    let none = SecretsSlot::new();
    none.provide(None);
    let account = Account::at(none.handle(), None, SERVO, server.api(), Gh::at("no-gh"));
    let refused = account.begin().await.expect_err("it is refused");
    assert!(matches!(refused, SignInProblem::NoStore(_)), "{refused}");
    assert_eq!(account.token(None).await, Ok(None));
    assert!(server.got().is_empty());
}

/// Two that need a new token at once ask for one, since GitHub takes the old one only once.
#[tokio::test]
async fn a_token_that_ended_is_renewed_once() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(&[TOKENS, r#"{"error":"bad_refresh_token"}"#]).await;
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(Some(now() + 10));
    let one = account(&safe, &server, home.path());
    let other = account(&safe, &server, home.path());
    let new = Ok(Some("ghu_new".to_owned()));
    let both = tokio::join!(one.token(None), other.token(None));
    assert_eq!(both, (new.clone(), new));
    let got = server.got();
    assert_eq!(got.len(), 1);
    let form = "client_id=Iv23test&grant_type=refresh_token&refresh_token=ghr_old";
    assert_eq!(got[0].body, form);
    let kept = safe.holds().expect("it is kept");
    assert_eq!(kept["login"], "you");
    assert_eq!(kept["refresh"], "ghr_new");
}

#[tokio::test]
async fn whoever_stops_waiting_does_not_lose_the_new_token() {
    let home = tempfile::tempdir().expect("a folder");
    let server = Server::start(|_| {
        std::thread::sleep(Duration::from_millis(200));
        json_of(TOKENS)
    });
    let server = server.await;
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(Some(0));
    let account = account(&safe, &server, home.path());
    let given_up = tokio::time::timeout(Duration::from_millis(50), account.token(None)).await;
    assert!(given_up.is_err());
    let kept = async {
        while safe.holds().expect("it is kept")["refresh"] != "ghr_new" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let kept = tokio::time::timeout(Duration::from_secs(20), kept).await;
    kept.expect("the new one is kept");
}

#[tokio::test]
async fn a_renewal_that_is_refused_signs_out_and_one_that_fails_does_not() {
    let home = tempfile::tempdir().expect("a folder");
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(Some(0));
    let away = Server::start(|_| (502, String::new(), "<html>".to_owned())).await;
    let token = account(&safe, &away, home.path()).token(None).await;
    let why = "GitHub's answer couldn't be read".to_owned();
    assert_eq!(token, Err(Problem::NotRenewed(why)));
    assert!(safe.holds().is_some());
    let odd = github(&[r#"{"error":"unverified_user_email"}"#]).await;
    let token = account(&safe, &odd, home.path()).token(None).await;
    let why = "GitHub answered with an error (unverified_user_email)".to_owned();
    assert_eq!(token, Err(Problem::NotRenewed(why)));
    assert!(safe.holds().is_some());

    // The second is what GitHub says about one that was used before.
    for over in [
        &[r#"{"error":"bad_refresh_token"}"#],
        &[r#"{"error":"incorrect_client_credentials"}"#],
    ] {
        safe.sign_in(Some(0));
        let server = github(over).await;
        let account = account(&safe, &server, home.path());
        assert_eq!(account.via(home.path()).await, Via::Nobody);
        assert!(safe.holds().is_none());
        assert_eq!(account.token(None).await, Ok(None));
    }
}

/// The old token is worth nothing once GitHub gave a new one, so that one has to be kept.
#[tokio::test]
async fn nothing_is_renewed_when_it_could_not_be_kept() {
    let home = tempfile::tempdir().expect("a folder");
    let server = github(&[TOKENS]).await;
    let safe = Arc::new(Safe {
        is_read_only: true,
        ..Safe::default()
    });
    safe.sign_in(Some(0));
    let token = account(&safe, &server, home.path()).token(None).await;
    let problem = token.expect_err("it is refused").to_string();
    assert!(problem.contains("the keychain takes nothing"), "{problem}");
    assert!(server.got().is_empty());
    assert!(safe.holds().is_some());
}

/// Two homes have two locks, and one keychain.
#[tokio::test]
async fn a_sign_in_that_another_servo_renewed_first_is_used() {
    let home = tempfile::tempdir().expect("a folder");
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(Some(0));
    let other = Arc::clone(&safe);
    let server = Server::start(move |_| {
        let kept = json!({"login": "you", "access": "ghu_other", "until": null,
            "refresh": "ghr_other"});
        let mut all = other.kept.lock().expect("a lock");
        all.insert(SECRET.to_owned(), kept.to_string());
        json_of(r#"{"error":"incorrect_client_credentials"}"#)
    });
    let server = server.await;
    let token = account(&safe, &server, home.path()).token(None).await;
    assert_eq!(token, Ok(Some("ghu_other".to_owned())));
    assert_eq!(safe.holds().expect("it is kept")["refresh"], "ghr_other");
}

/// A Servo that ends while GitHub answers used to lose the sign-in.
#[test]
fn the_end_of_the_runtime_does_not_lose_the_new_token() {
    let home = tempfile::tempdir().expect("a folder");
    let runtime = || {
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        builder.enable_all().build().expect("a runtime")
    };
    let away = runtime();
    let (asked, was_asked) = std::sync::mpsc::channel();
    let server = away.block_on(Server::start(move |_| {
        asked.send(()).expect("somebody waits");
        std::thread::sleep(Duration::from_millis(300));
        json_of(TOKENS)
    }));
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(Some(0));
    let account = account(&safe, &server, home.path());
    let here = runtime();
    here.spawn(async move { account.token(None).await });
    was_asked.recv().expect("GitHub is asked");
    here.shutdown_background();
    crate::settle(Duration::from_secs(20));
    assert_eq!(safe.holds().expect("it is kept")["refresh"], "ghr_new");
}
