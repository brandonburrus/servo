use servo_agent_plugin_github::SignInProblem;
use tokio::sync::oneshot;

use super::*;

#[test]
fn a_sign_in_is_told_once_unless_something_ends_it() {
    at_home(
        "rpc::tests::signing::a_sign_in_is_told_once_unless_something_ends_it",
        |root| async move {
            let app = app(&root);
            let mut other = Other::greeting(&app).await;
            let ends = |app: &Arc<App>| {
                let (end, ended) = oneshot::channel();
                let mine = app.signing.next();
                app.sign_in_with(mine, async move { ended.await.expect("it ends") })
                    .expect("nothing ended it");
                end
            };
            let mut first = ends(&app);
            let second = ends(&app);
            // Nobody waits for the first any more.
            first.closed().await;
            second.send(Ok("octo-cat".to_owned())).expect("it waits");
            let told = other.hears().await.expect("something is told");
            assert_eq!(told["method"], "github.signed_in", "{told}");
            assert_eq!(told["params"], json!({"login": "octo-cat"}));

            let denied = ends(&app);
            denied.send(Err(SignInProblem::Denied)).expect("it waits");
            let told = other.hears().await.expect("something is told");
            let said = json!({"failed": "denied",
                "reason": "the sign-in was refused on GitHub"});
            assert_eq!(told["params"], said);

            let mut cancelled = ends(&app);
            let answer = other.call("github.cancel", json!({})).await;
            assert_eq!(answer["result"], json!({}));
            cancelled.closed().await;

            // One that waits for GitHub's code has no task yet to end.
            let mine = app.signing.next();
            other.call("github.cancel", json!({})).await;
            let refused = app.sign_in_with(mine, async { Ok("octo-cat".to_owned()) });
            assert_eq!(refused, Err(crate::rpc::signing::cancelled()));
            // The answer to a call comes after whatever was told before it.
            assert!(other.call("github.cancel", json!({})).await["id"].is_u64());
        },
    );
}

#[test]
fn github_is_not_there_when_its_plugin_is_off() {
    at_home(
        "rpc::tests::signing::github_is_not_there_when_its_plugin_is_off",
        |root| async move {
            let config = root.join("home/.servo/config.json");
            std::fs::create_dir_all(config.parent().expect("a folder")).expect("made");
            std::fs::write(&config, r#"{"github": {"disabled": true}}"#).expect("written");
            let mut other = Other::greeting(&app(&root)).await;
            for method in ["github.status", "github.sign_in", "github.sign_out"] {
                let answer = other.call(method, json!({})).await;
                assert_eq!(answer["error"]["data"]["code"], "not_available", "{answer}");
            }
        },
    );
}
