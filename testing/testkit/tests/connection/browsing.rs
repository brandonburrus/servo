//! The browser that a client offers the commands of a session.

use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::connection::OfferBrowser;
use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{BrowserDone, BrowserLink};
use tokio_util::sync::CancellationToken;

use super::*;

/// An app, which writes its side of the connection itself.
struct App(BufReader<DuplexStream>);

impl App {
    async fn connect(host: &Host) -> Self {
        let mut app = Self(BufReader::new(host.accept().0));
        let hello = json!({"protocol": 10, "client": "surface", "version": "1.2.3"});
        app.call(1, "hello", hello).await;
        app.until(|line| line["id"] == 1 && line.get("result").is_some())
            .await;
        app
    }

    async fn call(&mut self, id: u64, method: &str, params: Value) {
        self.write(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
    }

    async fn write(&mut self, line: Value) {
        let line = format!("{line}\n");
        self.0.write_all(line.as_bytes()).await.expect("it reads");
    }

    /// The first line from now on that `is` says is the one.
    async fn until(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        soon("the host writes it", async {
            loop {
                let mut line = String::new();
                let read = self.0.read_line(&mut line).await.expect("it is there");
                assert!(read > 0, "the host is gone");
                let line: Value = serde_json::from_str(&line).expect("JSON");
                if is(&line) {
                    return line;
                }
            }
        })
        .await
    }
}

fn host(browser: &BrowserLink) -> Host {
    Host::with(Contributed {
        browser: Some(browser.clone()),
        ..Contributed::default()
    })
}

/// A command that runs in the browser until `cancel`.
fn running(link: &BrowserLink, cancel: &CancellationToken) -> JoinHandle<Result<BrowserDone>> {
    let (link, cancel) = (link.clone(), cancel.clone());
    let session = Arc::new(FakeSession::new(|_| {
        unreachable!("nothing asks for a snapshot")
    }));
    tokio::spawn(async move {
        let args = vec!["read".to_owned()];
        link.run(session, None, args, "/work", cancel).await
    })
}

#[tokio::test]
async fn a_command_runs_in_the_app_that_offered_its_browser_and_can_ask() {
    let link = BrowserLink::default();
    let host = host(&link);
    let mut app = App::connect(&host).await;
    app.call(2, "browser.offer", json!({})).await;
    let offered = app.until(|line| line["id"] == 2).await;
    assert_eq!(offered["result"], json!({}));
    app.call(3, "browser.offer", json!({})).await;
    let again = app.until(|line| line["id"] == 3).await;
    assert_eq!(again["result"], json!({}));

    // The owner turned it off and on again.
    app.call(5, "browser.offer", json!({"is_withdrawn": true}))
        .await;
    app.until(|line| line["id"] == 5).await;
    assert!(!link.is_offered());
    app.call(6, "browser.offer", json!({})).await;
    app.until(|line| line["id"] == 6).await;
    assert!(link.is_offered());

    let done = running(&link, &CancellationToken::new());
    let run = app.until(|line| line["method"] == "browser.run").await;
    let params = &run["params"];
    assert_eq!(
        (&params["args"], &params["cwd"]),
        (&json!(["read"]), &json!("/work"))
    );
    // The session behind this command has nobody to ask, and says so.
    let wants = json!({"type": "site", "site": "a.example", "address": "https://a.example/"});
    app.call(
        4,
        "browser.ask",
        json!({"run": params["run"], "wants": wants}),
    )
    .await;
    let asked = app.until(|line| line["id"] == 4).await;
    assert!(
        asked["error"].to_string().contains("cannot use a browser"),
        "{asked}"
    );
    let result = json!({"exit": 1, "stdout": "a page", "stderr": ""});
    app.write(json!({"jsonrpc": "2.0", "id": run["id"], "result": result}))
        .await;
    let done = soon("it is over", done).await.unwrap().expect("it ran");
    assert_eq!(done, BrowserDone::new(1, "a page", ""));
}

#[tokio::test]
async fn a_command_that_is_stopped_is_taken_back_and_one_whose_app_left_fails() {
    let link = BrowserLink::offered();
    let host = host(&link);
    let mut app = App::connect(&host).await;
    app.call(2, "browser.offer", json!({})).await;
    let offered = app.until(|line| line["id"] == 2).await;
    assert_eq!(offered["result"], json!({}));

    let cancel = CancellationToken::new();
    let stopped = running(&link, &cancel);
    let run = app.until(|line| line["method"] == "browser.run").await;
    cancel.cancel();
    let told = app.until(|line| line["method"] == "browser.cancel").await;
    assert_eq!(told["params"]["run"], run["params"]["run"]);
    assert!(soon("it is over", stopped).await.unwrap().is_err());

    let left = running(&link, &CancellationToken::new());
    app.until(|line| line["method"] == "browser.run").await;
    drop(app);
    let error = soon("it is over", left).await.unwrap().unwrap_err();
    assert!(error.to_string().contains("was closed"), "{error}");
    let error = soon("it is over", running(&link, &CancellationToken::new())).await;
    let error = error.unwrap().unwrap_err();
    assert!(error.to_string().contains("not running"), "{error}");
}

#[tokio::test]
async fn a_host_without_a_place_for_a_browser_says_so() {
    let host = Host::start();
    let surface = host.join().await;
    let refused = surface.client.call(OfferBrowser::default()).await;
    let error = refused.expect_err("it takes none");
    assert!(error.to_string().contains("takes no browser"), "{error}");
}
