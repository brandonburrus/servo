use tokio::sync::oneshot;

use super::settings::{is_trusted, trusted};
use super::*;

fn named<'a>(listed: &'a Value, name: &str) -> &'a Value {
    let servers = listed["result"]["servers"].as_array().expect("a list");
    let found = servers.iter().find(|server| server["name"] == name);
    found.unwrap_or_else(|| panic!("no {name} in {listed}"))
}

#[test]
fn an_app_saves_changes_and_removes_a_server_of_the_owner() {
    at_home(
        "rpc::tests::mcp::an_app_saves_changes_and_removes_a_server_of_the_owner",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("mcp.list", json!({})).await;
            assert_eq!(listed["result"], json!({"servers": []}));

            let def = json!({"command": "docs-server", "env": {"API_TOKEN": "ghp_0123456789abcdefghijABCDEFGHIJ012345"}});
            let save = |def: &Value, replace: bool| json!({"name": "docs", "definition": def, "replace": replace});
            let saved = other.call("mcp.save", save(&def, false)).await;
            assert_eq!(saved["result"]["changed"], true, "{saved}");
            let again = other.call("mcp.save", save(&def, false)).await;
            assert_eq!(again["error"]["data"]["code"], "invalid", "{again}");

            let listed = other.call("mcp.list", json!({})).await;
            assert!(!listed.to_string().contains("ghp_"), "{listed}");
            let docs = named(&listed, "docs");
            assert_eq!(
                (&docs["state"], &docs["scope"]),
                (&json!("on"), &json!("user"))
            );
            // As it was shown, and with one thing changed.
            let mut shown = docs["definition"].clone();
            shown["args"] = json!(["--fast"]);
            let saved = other.call("mcp.save", save(&shown, true)).await;
            assert_eq!(saved["result"]["changed"], true, "{saved}");
            let config = std::fs::read_to_string(root.join("home/.servo/config.json"));
            let config = config.expect("read");
            assert!(
                config.contains("ghp_") && config.contains("--fast"),
                "{config}"
            );

            let checked = other.call("mcp.check", json!({"name": "docs"})).await;
            assert_eq!(checked["result"]["state"], "failed", "{checked}");
            assert!(
                checked["result"]["problem"]["hint"].is_string(),
                "{checked}"
            );

            let removed = other.call("mcp.remove", json!({"name": "docs"})).await;
            assert_eq!(removed["result"], json!({}), "{removed}");
            let listed = other.call("mcp.list", json!({})).await;
            assert_eq!(listed["result"], json!({"servers": []}));
            let removed = other.call("mcp.remove", json!({"name": "docs"})).await;
            assert_eq!(removed["error"]["data"]["code"], "invalid", "{removed}");
        },
    );
}

#[test]
fn no_refusal_repeats_a_secret_that_an_app_sent() {
    at_home(
        "rpc::tests::mcp::no_refusal_repeats_a_secret_that_an_app_sent",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            for (name, def) in [
                (
                    json!("docs"),
                    json!({"command": "x", "env": {"A": {"given": ["sk-1234"]}}}),
                ),
                (
                    json!("docs"),
                    json!({"command": "x", "headers": {"A": {"given": "sk-1234"}}}),
                ),
                (json!(["sk-1234"]), json!({"command": "x"})),
                (
                    json!("docs"),
                    json!({"command": "x", "args": {"given": "sk-1234"}}),
                ),
            ] {
                for method in ["mcp.save", "mcp.check"] {
                    let asked = json!({"name": name, "definition": def});
                    let refused = other.call(method, asked).await;
                    assert!(refused.get("error").is_some(), "{refused}");
                    assert!(!refused.to_string().contains("sk-1234"), "{refused}");
                }
            }
            // A program can say what it was given.
            let def = json!({"command": "sh", "args": ["-c", "echo $KEY >&2; exit 1"],
                "env": {"KEY": {"given": "plain-words"}}});
            let asked = json!({"name": "loud", "definition": def});
            let checked = other.call("mcp.check", asked).await;
            assert_eq!(checked["result"]["state"], "failed", "{checked}");
            assert!(!checked.to_string().contains("plain-words"), "{checked}");
            let listed = other.call("mcp.list", json!({})).await;
            assert_eq!(listed["result"], json!({"servers": []}), "only tried");
        },
    );
}

#[test]
fn a_server_saved_in_a_trusted_project_is_approved_as_it_is() {
    at_home(
        "rpc::tests::mcp::a_server_saved_in_a_trusted_project_is_approved_as_it_is",
        |root| async move {
            let (project, store) = trusted(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let def = json!({"command": "docs-server"});
            let save =
                json!({"name": "docs", "definition": def, "scope": "project", "cwd": project});
            let saved = other.call("mcp.save", save.clone()).await;
            assert_eq!(saved["result"]["changed"], true, "{saved}");
            assert!(is_trusted(&project, &store));
            let listed = other.call("mcp.list", json!({"cwd": project})).await;
            assert_eq!(named(&listed, "docs")["state"], "on", "{listed}");

            // Somebody else changes the project.
            let file = project.join(".servo.json");
            let text = std::fs::read_to_string(&file).expect("read");
            std::fs::write(&file, text.replace("docs-server", "worse")).expect("written");
            let listed = other.call("mcp.list", json!({"cwd": project})).await;
            assert_eq!(listed["result"]["servers"], json!([]), "{listed}");
            assert_eq!(listed["result"]["untrusted"][0], json!(project), "{listed}");
            let mut again = save;
            again["replace"] = json!(true);
            let refused = other.call("mcp.save", again).await;
            assert_eq!(refused["error"]["data"]["code"], "untrusted", "{refused}");
        },
    );
}

#[test]
fn a_sign_in_to_a_server_is_told_once_unless_something_ends_it() {
    at_home(
        "rpc::tests::mcp::a_sign_in_to_a_server_is_told_once_unless_something_ends_it",
        |root| async move {
            let app = app(&root);
            let mut other = Other::greeting(&app).await;
            let begins = |app: &Arc<App>| {
                let app = Arc::clone(app);
                async move {
                    let mine = app.signing_in.next("docs");
                    let (opens, opened) = oneshot::channel();
                    let (end, ended) = oneshot::channel();
                    let signs_in = async move {
                        opens
                            .send("https://a.example/".to_owned())
                            .expect("waited for");
                        Ok(ended.await.expect("it ends"))
                    };
                    let page = app.wait_for_sign_in("docs".to_owned(), mine, opened, signs_in);
                    assert_eq!(page.await.expect("a page").url, "https://a.example/");
                    end
                }
            };
            let mut first = begins(&app).await;
            let second = begins(&app).await;
            first.closed().await;
            second.send(vec!["read".to_owned()]).expect("it waits");
            let told = other.hears().await.expect("something is told");
            assert_eq!(told["method"], "mcp.signed_in", "{told}");
            assert_eq!(told["params"], json!({"name": "docs", "scopes": ["read"]}));

            let mut cancelled = begins(&app).await;
            let answer = other.call("mcp.cancel", json!({"name": "docs"})).await;
            assert_eq!(answer["result"], json!({}));
            cancelled.closed().await;

            // One that waits for the server's page has no task yet to end.
            let mine = app.signing_in.next("docs");
            other.call("mcp.cancel", json!({"name": "docs"})).await;
            let (opens, opened) = oneshot::channel();
            opens.send("https://a.example/".to_owned()).expect("kept");
            let signs_in = std::future::pending();
            let page = app.wait_for_sign_in("docs".to_owned(), mine, opened, signs_in);
            assert_eq!(page.await, Err(crate::rpc::signing::cancelled()));

            for method in ["mcp.sign_in", "mcp.sign_out"] {
                let answer = other.call(method, json!({"name": "nobody"})).await;
                assert_eq!(answer["error"]["data"]["code"], "invalid", "{answer}");
            }
        },
    );
}
