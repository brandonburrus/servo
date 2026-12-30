use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::*;
use crate::account::tests::{Safe, account};
use crate::api::tests::{Got, Says, Server, json_of};

fn shop() -> Repository {
    Repository::on_github("you/shop").expect("a repository")
}

/// What GitHub lists of the app: where it is installed, and what the owner chose there.
fn listed(got: &Got, installed: &Value, chosen: &Value) -> Option<Says> {
    let path = got.line.split(' ').nth(1).expect("a path");
    match path.split('?').next().expect("a path") {
        "/user/installations" => Some(json_of(
            &json!({ "installations": [installed] }).to_string(),
        )),
        "/user/installations/7/repositories" => {
            Some(json_of(&json!({ "repositories": [chosen] }).to_string()))
        }
        _ => None,
    }
}

fn installed() -> Value {
    json!({ "id": 7, "account": { "login": "You" }, "suspended_at": null,
        "permissions": { "contents": "write", "pull_requests": "write" } })
}

fn chosen() -> Value {
    json!({ "full_name": "you/Shop", "permissions": { "push": true } })
}

#[tokio::test]
async fn the_sign_in_changes_only_what_it_reaches() {
    let mut elsewhere = installed();
    elsewhere["account"]["login"] = json!("acme");
    let mut suspended = installed();
    suspended["suspended_at"] = json!("2026-12-28T00:00:00Z");
    let mut reads = installed();
    reads["permissions"]["contents"] = json!("read");
    let mut other = chosen();
    other["full_name"] = json!("you/shop-two");
    let mut theirs = chosen();
    theirs["permissions"]["push"] = json!(false);
    for (installed, chosen, reaches) in [
        (installed(), chosen(), true),
        (elsewhere, chosen(), false),
        (suspended, chosen(), false),
        (reads, chosen(), false),
        (installed(), other, false),
        (installed(), theirs, false),
    ] {
        let home = tempfile::tempdir().expect("a folder");
        let what = format!("{installed} {chosen}");
        let server =
            Server::start(move |got| listed(got, &installed, &chosen).expect("it is listed")).await;
        let safe: Arc<Safe> = Arc::default();
        let account = account(&safe, &server, home.path());
        let reach = Reach::default();
        let writer = reach.writer(&account, &shop()).await.expect("an answer");
        assert!(writer.is_none(), "nobody is signed in");
        assert!(server.got().is_empty());
        safe.sign_in(None);
        for _ in 0..2 {
            let writer = reach.writer(&account, &shop()).await.expect("an answer");
            assert_eq!(writer.is_some(), reaches, "{what}");
        }
        assert!(server.got().len() <= 2, "it is asked once in a while");
    }
}

#[tokio::test]
async fn a_change_stays_in_the_repository_and_brings_back_githubs_reason() {
    let home = tempfile::tempdir().expect("a folder");
    let server = Server::start(|got| {
        listed(got, &installed(), &chosen()).unwrap_or_else(|| match got.line.as_str() {
            "PUT /repos/you/shop/pulls/312/merge HTTP/1.1" => (
                409,
                String::new(),
                r#"{"message":"Head changed"}"#.to_owned(),
            ),
            "POST /graphql HTTP/1.1" => json_of(r#"{"errors":[{"message":"No thread"}]}"#),
            "GET /repos/you/shop/pulls/312/merge-async/a HTTP/1.1" => {
                json_of(r#"{"status":"merged"}"#)
            }
            _ => (204, String::new(), String::new()),
        })
    })
    .await;
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(None);
    let account = account(&safe, &server, home.path());
    let writer = Reach::default().writer(&account, &shop()).await;
    let writer = writer.expect("an answer").expect("it reaches");
    let before = server.got().len();

    let said = json!({ "body": "Hi" });
    let done = writer.send(GitHubMethod::Post, "issues/1/comments", said.clone());
    assert_eq!(done.await, Ok(Value::Null));
    let refused = writer.send(GitHubMethod::Put, "pulls/312/merge", said);
    let refusal = refused.await.expect_err("refused");
    assert_eq!(refusal.status, Some(409));
    assert_eq!(refusal.answer, Some(json!({ "message": "Head changed" })));
    let asked = writer.send(GitHubMethod::Get, "pulls/312/merge-async/a", Value::Null);
    assert_eq!(asked.await, Ok(json!({ "status": "merged" })));
    let refused = writer.mutate("mutation { a }", json!({})).await;
    let refusal = refused.expect_err("an error in a good answer is one");
    assert_eq!(refusal.status, Some(200));

    let got = server.got().split_off(before);
    assert_eq!(
        got[0].line,
        "POST /repos/you/shop/issues/1/comments HTTP/1.1"
    );
    assert_eq!(got[0].body, r#"{"body":"Hi"}"#);
    assert!(got[0].headers.contains("authorization: bearer ghu_old"));

    let outside = writer.send(GitHubMethod::Put, "../../user", Value::Null);
    assert!(outside.await.is_err());
    assert!(writer.mutate("query { viewer }", json!({})).await.is_err());
    assert_eq!(server.got().len(), before + 4, "neither was sent");
    let password = writer.password().await.expect("signed in");
    assert_eq!(password.expose_secret(), "ghu_old");
}

#[tokio::test]
async fn a_change_that_a_stale_token_was_refused_is_made_with_a_new_one() {
    let home = tempfile::tempdir().expect("a folder");
    let is_away = Arc::new(AtomicBool::new(false));
    let away = Arc::clone(&is_away);
    let server = Server::start(move |got| match () {
        () if away.load(Ordering::SeqCst) => (502, String::new(), String::new()),
        () if got.line.contains("access_token") => json_of(r#"{"access_token":"ghu_new"}"#),
        () if got.headers.contains("ghu_old") => (401, String::new(), String::new()),
        () => listed(got, &installed(), &chosen()).unwrap_or_else(|| json_of("{}")),
    })
    .await;
    let safe: Arc<Safe> = Arc::default();
    safe.sign_in(None);
    let account = account(&safe, &server, home.path());
    let reach = Reach::default();
    let writer = reach.writer(&account, &shop()).await.expect("an answer");
    let writer = writer.expect("it reaches");
    safe.sign_in(None);
    let sent = writer.send(GitHubMethod::Post, "pulls", json!({}));
    assert_eq!(sent.await, Ok(json!({})));

    // GitHub is away for a while, which changes nothing about what is reached.
    is_away.store(true, Ordering::SeqCst);
    let long_ago = Instant::now().checked_sub(GOOD_FOR);
    *reach.0.lock().await = Some((long_ago.expect("a time"), true));
    let still = reach.writer(&account, &shop()).await.expect("as before");
    assert!(still.is_some());
    let first = Reach::default().writer(&account, &shop()).await;
    assert_eq!(first.expect_err("not known"), GitHubProblem::Status(502));
}

#[cfg(unix)]
#[tokio::test]
async fn gh_changes_the_repository_and_brings_back_githubs_reason() {
    let home = tempfile::tempdir().expect("a folder");
    let script = r#"for word; do echo "$word"; done > asked; cat >> asked
        case "$*" in
            *refused*) echo '{"message":"No"}'; echo 'gh: No (HTTP 422)' >&2; exit 1;;
            *graphql*) echo '{"data":{}}';;
        esac"#;
    let writer = GhWriter {
        gh: crate::gh::tests::scripted(home.path(), script),
        folder: home.path().to_owned(),
        repository: shop(),
    };
    let asked = || std::fs::read_to_string(home.path().join("asked")).expect("it was asked");
    let done = writer.send(GitHubMethod::Patch, "pulls/7", json!({"body": "Hi"}));
    assert_eq!(done.await, Ok(Value::Null));
    assert_eq!(
        asked(),
        "api\n--hostname\ngithub.com\n--method\nPATCH\nrepos/you/shop/pulls/7\n--input\n-\n\
         {\"body\":\"Hi\"}"
    );
    let refused = writer.send(GitHubMethod::Delete, "refused", json!({}));
    let refusal = refused.await.expect_err("refused");
    assert_eq!(refusal.status, Some(422));
    assert_eq!(refusal.answer, Some(json!({"message": "No"})));
    let done = writer.mutate("mutation { a }", json!({"id": "x"}));
    assert_eq!(done.await, Ok(json!({"data": {}})));
    assert!(asked().ends_with(r#"{"query":"mutation { a }","variables":{"id":"x"}}"#));

    let outside = writer.send(GitHubMethod::Put, "../../user", Value::Null);
    assert!(outside.await.is_err());
    assert!(writer.mutate("query { viewer }", json!({})).await.is_err());
}
