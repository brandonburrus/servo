use std::sync::Arc;

use super::*;
use crate::account::tests::{Safe, account};
use crate::api::tests::{Server, json_of};
use crate::gh::tests::scripted;

/// One that has `gh` only.
impl From<Gh> for Asker {
    fn from(gh: Gh) -> Self {
        Self::new(gh, None)
    }
}

const SOON: Duration = Duration::from_secs(20);
const GH: &str = "touch asked; echo by-gh";

fn at(host: &str) -> Repository {
    let url = format!("https://{host}/you/shop");
    Repository::of_remote(&url).expect("a repository")
}

#[tokio::test]
async fn the_sign_in_is_used_for_github_and_gh_for_all_else() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path();
    let server = Server::start(|_| json_of(r#""by-servo""#)).await;
    let safe: Arc<Safe> = Arc::default();
    let asker = Asker::new(scripted(folder, GH), Some(account(&safe, &server, folder)));
    let get = async |host: &str| {
        let said = asker.get(folder, &at(host), "pulls", SOON).await;
        String::from_utf8(said.expect("an answer")).expect("text")
    };
    assert_eq!(get("github.com").await, "by-gh\n", "nobody is signed in");
    safe.sign_in(None);
    std::fs::remove_file(folder.join("asked")).expect("it was asked");
    assert_eq!(get("github.com").await, "\"by-servo\"");
    let shop = at("github.com");
    let said = asker.query(folder, &shop, "query { a }", Some(7), SOON);
    said.await.expect("an answer");
    let said = asker.job_log(folder, &shop, 5, 100, SOON).await;
    assert_eq!(said.expect("a log"), b"\"by-servo\"");
    assert!(!folder.join("asked").exists(), "gh was run");
    let got = server.got();
    assert_eq!(got[0].line, "GET /repos/you/shop/pulls HTTP/1.1");
    let variables = r#""variables":{"owner":"you","name":"shop","number":7}"#;
    assert!(got[1].body.contains(variables), "{got:?}");
    assert_eq!(
        got[2].line,
        "GET /repos/you/shop/actions/jobs/5/logs HTTP/1.1"
    );

    assert_eq!(get("ghe.test").await, "by-gh\n");
    assert_eq!(server.got().len(), 3);
}

/// The owner can withdraw a sign-in on GitHub, and Servo learns of it by a refusal.
#[tokio::test]
async fn a_token_that_is_refused_is_renewed_or_given_up() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path();
    for (renewed, answer) in [
        (r#"{"access_token":"ghu_new"}"#, "\"by-servo\""),
        (r#"{"error":"bad_refresh_token"}"#, "by-gh\n"),
    ] {
        let server = Server::start(move |got| match () {
            () if got.line.contains("access_token") => json_of(renewed),
            () if got.headers.contains("ghu_old") => (401, String::new(), String::new()),
            () => json_of(r#""by-servo""#),
        });
        let safe: Arc<Safe> = Arc::default();
        safe.sign_in(None);
        let account = account(&safe, &server.await, folder);
        let asker = Asker::new(scripted(folder, GH), Some(account));
        let said = asker.get(folder, &at("github.com"), "pulls", SOON).await;
        assert_eq!(said.expect("an answer"), answer.as_bytes());
    }
}
