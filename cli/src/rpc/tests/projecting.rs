//! Chats, and making one a project.

use std::path::Path;

use servo_agent_core::chats_folder;

use super::*;

/// Have the chat [`STORED`] with a note in its folder. Nothing runs it.
fn stored_chat(root: &Path) -> PathBuf {
    let folder = chats_folder(&root.join("home/.servo")).join(STORED);
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("note.txt"), "in it").expect("written");
    store_session(root, STORED, folder.to_str().expect("UTF-8"));
    folder
}

/// Name the chat, which writes the index that says where it is.
async fn indexed(other: &mut Other) {
    let name = json!({"id": STORED, "name": "The shed"});
    let named = other.call("sessions.rename", name).await;
    assert_eq!(named["result"]["title"], "The shed", "{named}");
}

async fn refused(other: &mut Other, params: Value) -> Value {
    let refused = other.call("sessions.make_project", params).await;
    refused["error"]["data"]["code"].clone()
}

#[test]
fn a_stored_chat_becomes_a_project_with_its_files() {
    at_home(
        "rpc::tests::projecting::a_stored_chat_becomes_a_project_with_its_files",
        |root| async move {
            let chat = stored_chat(&root);
            let mut other = Other::greeting(&app(&root)).await;
            indexed(&mut other).await;
            let project = root.join("notes");
            let make = json!({"id": STORED, "path": project, "name": "Notes", "git": true});
            let made = other.call("sessions.make_project", make).await;
            assert_eq!(made["result"], json!({}), "{made}");
            let project = project.canonicalize().expect("it is there");
            let note = std::fs::read_to_string(project.join("note.txt"));
            assert_eq!(note.expect("it came along"), "in it");
            assert!(project.join(".git").is_dir());
            assert!(!chat.exists());

            let listed = other.call("sessions.list", json!({})).await;
            let row = &listed["result"]["sessions"][0];
            assert_eq!(row["cwd"], json!(project), "{listed}");
            assert_eq!(row["chat"], Value::Null, "{listed}");
            let places = other.call("workspaces.list", json!({})).await;
            let place = &places["result"]["workspaces"][0];
            assert_eq!(place["name"], "Notes", "{places}");

            let card = other.call("sessions.card", json!({"id": STORED})).await;
            assert_eq!(card["result"]["model"], "mock/scenario", "{card}");
            assert_eq!(card["result"]["text"]["text"], "tidy the shed", "{card}");

            let again = json!({"id": STORED, "path": root.join("more")});
            assert_eq!(refused(&mut other, again).await, "invalid", "no chat now");
            assert!(!root.join("more").exists());
        },
    );
}

#[test]
fn a_chat_that_cannot_become_a_project_stays_as_it_was() {
    at_home(
        "rpc::tests::projecting::a_chat_that_cannot_become_a_project_stays_as_it_was",
        |root| async move {
            let chat = stored_chat(&root);
            let mut other = Other::greeting(&app(&root)).await;
            indexed(&mut other).await;
            let servo = root.join("home/.servo");
            for (path, code) in [
                (root.join("project"), "exists"),
                (servo.join("notes"), "denied"),
            ] {
                let make = json!({"id": STORED, "path": path});
                assert_eq!(refused(&mut other, make).await, code, "{path:?}");
            }
            let make = json!({"id": "01JR0000000000000000000NON", "path": root.join("notes")});
            assert_eq!(refused(&mut other, make).await, "not_found");

            // Its files cannot be copied, so what was made of the project goes again.
            std::fs::remove_dir_all(&chat).expect("removed");
            let make = json!({"id": STORED, "path": root.join("notes")});
            let answer = other.call("sessions.make_project", make).await;
            assert!(answer["error"].is_object(), "{answer}");
            assert!(!root.join("notes").exists());
            let listed = other.call("sessions.list", json!({})).await;
            let row = &listed["result"]["sessions"][0];
            assert_eq!(row["cwd"], json!(chat), "{listed}");
        },
    );
}

#[test]
fn a_chat_that_is_open_goes_on_in_its_project() {
    at_home(
        "rpc::tests::projecting::a_chat_that_is_open_goes_on_in_its_project",
        |root| async move {
            let chat = stored_chat(&root);
            let mut other = Other::greeting(&app(&root)).await;
            let both = json!({"new": {"chat": true, "cwd": root.join("project")}});
            let worktree = json!({"new": {"chat": true, "worktree": {"new": null}}});
            for new in [both, worktree, json!({"new": {}})] {
                let refused = other.call("sessions.open", new).await;
                assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");
            }
            let opened = other.call("sessions.open", json!({"id": STORED})).await;
            let opened = &opened["result"]["opened"];
            indexed(&mut other).await;
            let card = other.call("sessions.card", json!({"id": STORED})).await;
            assert_eq!(card["result"]["jobs"], 0, "{card}");

            let project = root.join("notes");
            let make = json!({"id": STORED, "path": project});
            let call = other.ask("sessions.make_project", make).await;
            let (mut moved, mut made) = (None, None);
            while moved.is_none() || made.is_none() {
                let said = other.hears().await.expect("it goes on");
                assert!(said.get("error").is_none(), "{said}");
                if said["method"] == "sessions.moved" {
                    moved = Some(said["params"].clone());
                } else if said["id"] == call && said.get("method").is_none() {
                    made = Some(said["result"].clone());
                }
            }
            assert_eq!(made, Some(json!({})));
            let project = project.canonicalize().expect("it is there");
            let there = json!({"handle": opened["handle"], "id": STORED, "cwd": project});
            assert_eq!(moved, Some(there));
            assert!(project.join("note.txt").is_file());
            assert!(!chat.exists());
            other.call("sessions.stop", json!({"id": STORED})).await;
        },
    );
}

#[test]
fn a_chat_that_nobody_wrote_in_is_no_project_yet() {
    at_home(
        "rpc::tests::projecting::a_chat_that_nobody_wrote_in_is_no_project_yet",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let new = json!({"new": {"chat": true}});
            let opened = other.call("sessions.open", new).await;
            let id = &opened["result"]["opened"]["id"];
            let make = json!({"id": id, "path": root.join("notes")});
            let refused = other.call("sessions.make_project", make).await;
            let problem = refused["error"]["message"].as_str().expect("refused");
            assert!(problem.contains("send a message"), "{refused}");
            assert!(!root.join("notes").exists());
            other.call("sessions.stop", json!({"id": id})).await;
        },
    );
}
