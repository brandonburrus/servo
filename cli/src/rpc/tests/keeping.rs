use std::path::Path;

use super::*;
use crate::worktree::testing::repository;

/// Each home has the session [`STORED`] in a repository.
fn stored(root: &Path) -> PathBuf {
    let project = root.join("project").canonicalize().expect("a folder");
    repository(&project, false);
    store_session(root, STORED, project.to_str().expect("UTF-8"));
    project
}

fn code(answer: &Value) -> &str {
    answer["error"]["data"]["code"].as_str().unwrap_or_default()
}

#[test]
fn an_app_finds_names_keeps_and_archives_a_stored_session() {
    at_home(
        "rpc::tests::keeping::an_app_finds_names_keeps_and_archives_a_stored_session",
        |root| async move {
            stored(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let find = json!({"text": "SHED tidy"});
            let found = other.call("sessions.search", find.clone()).await;
            let row = &found["result"]["sessions"][0];
            assert_eq!(row["session"]["id"], STORED, "{found}");
            assert_eq!(row["matches"][1]["kind"], "prompt", "{found}");
            assert_eq!(row["matches"][1]["seq"], 2, "{found}");
            assert!(found["result"].get("cut").is_none(), "{found}");
            let nothing = json!({"text": "greenhouse"});
            let nothing = other.call("sessions.search", nothing).await;
            assert_eq!(nothing["result"]["sessions"], json!([]), "{nothing}");

            let name = json!({"id": STORED, "name": "  The shed "});
            let named = other.call("sessions.rename", name).await;
            assert_eq!(named["result"]["title"], "The shed", "{named}");
            let keep = json!({"id": STORED, "kept": true});
            assert_eq!(
                other.call("sessions.keep", keep.clone()).await["result"],
                json!({"changed": true})
            );
            assert_eq!(
                other.call("sessions.keep", keep).await["result"],
                json!({"changed": false})
            );
            let seen = json!({"id": STORED});
            assert_eq!(other.call("sessions.seen", seen).await["result"], json!({}));
            let listed = other.call("sessions.list", json!({})).await;
            let row = &listed["result"]["sessions"][0];
            assert_eq!(row["title"], "The shed", "{listed}");
            assert_eq!(row["kept"], true, "{listed}");

            let there = || servo_agent_core::host::Teller::is_there(&root.join("home/.servo"));
            for on in [true, true, false] {
                let told = other.call("sessions.tell", json!({"on": on})).await;
                assert_eq!(told["result"], json!({}), "{told}");
                assert_eq!(there(), on);
            }

            let archive = json!({"id": STORED, "archived": true});
            let archived = other.call("sessions.archive", archive).await;
            assert_eq!(archived["result"], json!({"changed": true}), "{archived}");
            let listed = other.call("sessions.list", json!({})).await;
            assert_eq!(listed["result"]["sessions"], json!([]), "{listed}");
            let found = other.call("sessions.search", find).await;
            let row = &found["result"]["sessions"][0]["session"];
            assert_eq!(row["archived"], true, "{found}");
            let back = json!({"id": STORED, "archived": false});
            other.call("sessions.archive", back).await;
            let listed = other.call("sessions.list", json!({})).await;
            assert_eq!(listed["result"]["sessions"][0]["id"], STORED, "{listed}");
        },
    );
}

#[test]
fn the_newest_of_a_session_is_read_without_opening_it() {
    at_home(
        "rpc::tests::keeping::the_newest_of_a_session_is_read_without_opening_it",
        |root| async move {
            stored(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let asked = json!({"id": STORED});
            let newest = other.call("sessions.events", asked).await;
            let text = newest["result"]["events"].to_string();
            assert!(text.contains("tidy the shed"), "{newest}");
            let asked = json!({"id": STORED, "around": 2});
            let around = other.call("sessions.events", asked).await;
            let text = around["result"]["events"].to_string();
            assert!(text.contains("tidy the shed"), "{around}");
            let asked = json!({"id": "01NONE"});
            let none = other.call("sessions.events", asked).await;
            assert!(none.get("error").is_some(), "{none}");
        },
    );
}

/// Whatever branch its folder is on: others work there too.
#[test]
fn a_session_says_which_branches_hold_its_work() {
    at_home(
        "rpc::tests::keeping::a_session_says_which_branches_hold_its_work",
        |root| async move {
            stored(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("sessions.list", json!({})).await;
            let row = &listed["result"]["sessions"][0];
            assert_eq!(row["branch"], "main", "{listed}");
            assert_eq!(row.get("worked"), None, "{listed}");

            let dir = root.join("home/.servo/sessions").join(STORED);
            let plugin = dir.join("plugins/github");
            std::fs::create_dir_all(&plugin).expect("a folder");
            let kept = r#"{"branches": ["sheds", "shelves"]}"#;
            std::fs::write(plugin.join("worked.json"), kept).expect("written");
            let from = json!({"id": STORED, "branch": "doors"});
            let said = other.call("sessions.started_from", from).await;
            assert_eq!(said["result"], json!({}), "{said}");
            let listed = other.call("sessions.list", json!({})).await;
            let row = &listed["result"]["sessions"][0];
            assert_eq!(
                row["worked"],
                json!(["doors", "sheds", "shelves"]),
                "{listed}"
            );
        },
    );
}

#[test]
fn a_session_is_deleted_only_as_it_was_shown() {
    at_home(
        "rpc::tests::keeping::a_session_is_deleted_only_as_it_was_shown",
        |root| async move {
            stored(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let id = json!({"id": STORED});
            let shown = other.call("sessions.deletion", id.clone()).await;
            let mut agreed = shown["result"].clone();
            assert_eq!(agreed["messages"], 1, "{shown}");
            let dir = root.join("home/.servo/sessions").join(STORED);

            let name = json!({"id": STORED, "name": "The shed"});
            other.call("sessions.rename", name).await;
            let refused = other
                .call("sessions.delete", json!({"agreed": agreed}))
                .await;
            assert_eq!(code(&refused), "changed", "{refused}");
            assert!(dir.is_dir());

            agreed = other.call("sessions.deletion", id).await["result"].take();
            let gone = other
                .call("sessions.delete", json!({"agreed": agreed}))
                .await;
            assert_eq!(gone["result"]["left"], json!([]), "{gone}");
            assert!(!dir.exists());
        },
    );
}

#[test]
fn an_export_is_a_new_file_and_never_written_over_another() {
    at_home(
        "rpc::tests::keeping::an_export_is_a_new_file_and_never_written_over_another",
        |root| async move {
            stored(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let out = root.join("shed.md");
            let asked = json!({"id": STORED, "out": out});
            let written = other.call("sessions.export", asked.clone()).await;
            let text = std::fs::read_to_string(&out).expect("read");
            assert!(text.contains("tidy the shed"), "{text}");
            assert_eq!(written["result"]["bytes"], text.len(), "{written}");
            let again = other.call("sessions.export", asked).await;
            assert_eq!(code(&again), "exists", "{again}");
            let beside = json!({"id": STORED, "out": "shed.md"});
            let beside = other.call("sessions.export", beside).await;
            let path = beside["result"]["path"].as_str().expect("a path");
            assert_eq!(Path::new(path), root.join("home/.servo/exports/shed.md"));

            let named = json!({"id": STORED, "format": "json"});
            let named = other.call("sessions.export", named).await;
            let path = named["result"]["path"].as_str().expect("a path");
            assert!(Path::new(path).starts_with(root.join("home/.servo/exports")));
        },
    );
}

#[test]
fn what_is_new_in_a_fork_is_shown_taken_and_put_back() {
    at_home(
        "rpc::tests::keeping::what_is_new_in_a_fork_is_shown_taken_and_put_back",
        |root| async move {
            let project = stored(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let forked = other.call("sessions.fork", json!({"id": STORED})).await;
            let forked = &forked["result"];
            assert_eq!(forked["kind"], "made", "{forked}");
            assert_eq!(forked["turn"], 1, "{forked}");
            let worktree = Path::new(forked["worktree"].as_str().expect("a worktree"));
            std::fs::write(worktree.join("shelf.txt"), "oak\n").expect("written");

            let id = json!({"id": forked["id"]});
            let shown = other.call("sessions.fork_changes", id.clone()).await;
            let changes = &shown["result"];
            assert_eq!(changes["files"][0]["path"], "shelf.txt", "{shown}");
            let file = json!({
                "id": forked["id"], "seen": changes["seen"], "path": "shelf.txt",
            });
            let file = other.call("sessions.fork_file", file).await;
            assert!(file["result"].to_string().contains("oak"), "{file}");

            std::fs::write(worktree.join("shelf.txt"), "pine\n").expect("written");
            let take = |seen: &Value| json!({"id": forked["id"], "seen": seen});
            let refused = other.call("sessions.take", take(&changes["seen"])).await;
            assert_eq!(code(&refused), "changed", "{refused}");
            assert!(!project.join("shelf.txt").exists());

            let shown = other.call("sessions.fork_changes", id.clone()).await;
            let taken = take(&shown["result"]["seen"]);
            let taken = other.call("sessions.take", taken).await;
            assert_eq!(taken["result"]["files"], json!(["shelf.txt"]), "{taken}");
            let text = std::fs::read_to_string(project.join("shelf.txt"));
            assert_eq!(text.expect("read"), "pine\n");
            let back = other.call("sessions.untake", id).await;
            assert_eq!(back["result"]["files"], json!(["shelf.txt"]), "{back}");
            assert!(!project.join("shelf.txt").exists());
        },
    );
}

#[tokio::test]
async fn another_search_ends_the_one_before() {
    let searching = crate::rpc::keeping::Searching::default();
    let first = searching.next();
    let second = searching.next();
    assert!(first.await.is_err(), "its end is gone");
    let mut second = second;
    assert!(
        second
            .try_recv()
            .is_err_and(|why| { why == tokio::sync::oneshot::error::TryRecvError::Empty })
    );
}

#[test]
fn a_card_says_what_a_stored_session_is_about() {
    at_home(
        "rpc::tests::keeping::a_card_says_what_a_stored_session_is_about",
        |root| async move {
            stored(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let id = json!({"id": STORED});
            let card = &other.call("sessions.card", id).await["result"];
            assert_eq!(card["text"]["from"], "user", "{card}");
            assert!(card["text"]["text"].is_string(), "{card}");
            assert!(card["model"].as_str().is_some_and(|it| it.contains('/')));
            assert_eq!(card["jobs"], 0, "{card}");
            // Nothing runs it that could say so, and no reply says how full it is.
            assert_eq!(card["cost"], 0, "it asked no model: {card}");
            for unknown in ["changes", "context"] {
                assert!(card.get(unknown).is_none(), "{card}");
            }
            let gone = other.call("sessions.card", json!({"id": "gone"})).await;
            assert_eq!(code(&gone), "not_found", "{gone}");

            let pin = json!({"id": STORED, "pinned": true});
            assert_eq!(other.call("sessions.pin", pin).await["result"], json!({}));
            let listed = other.call("sessions.list", json!({})).await;
            let row = &listed["result"]["sessions"][0];
            assert_eq!(row["pinned"], true, "{listed}");
            assert!(row.get("kept").is_none(), "{listed}");
        },
    );
}
