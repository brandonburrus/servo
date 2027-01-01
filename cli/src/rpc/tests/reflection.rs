use std::fs;

use super::settings::trusted;
use super::*;

#[test]
fn an_app_decides_what_reflection_suggests() {
    at_home(
        "rpc::tests::reflection::an_app_decides_what_reflection_suggests",
        |root| async move {
            let (project, _) = trusted(&root);
            let project = project.canonicalize().expect("it is there");
            let does = json!({"line": {"line": "Use pnpm", "folder": null, "instead_of": null}});
            let one = json!({"id": "1", "session": "", "at": 1, "does": does, "rank": 0, "state": "waits"});
            let all = json!({"projects": {project.to_str().expect("UTF-8"): [one]}});
            let kept = root.join("home/.servo/plugins/reflection");
            fs::create_dir_all(&kept).expect("made");
            fs::write(kept.join("suggestions.json"), all.to_string()).expect("written");
            let other_project = root.join("strange");
            fs::create_dir_all(other_project.join(".git")).expect("made");
            fs::write(other_project.join(".servo.json"), "{}").expect("written");

            let mut other = Other::greeting(&app(&root)).await;
            // What is not trusted hides nothing of the others.
            let listed = other
                .call("reflection.read", json!({"cwds": [other_project, project]}))
                .await;
            let report = &listed["result"];
            assert_eq!(report["settings"]["auto"], json!(false), "{listed}");
            assert_eq!(report["suggestions"][0]["title"], "Use pnpm", "{listed}");
            assert_eq!(report["suggestions"][0]["state"], "waits", "{listed}");
            assert_eq!(report["suggestions"].as_array().map(Vec::len), Some(1));

            let which = json!({"cwd": project, "id": "1"});
            let read = other.call("reflection.suggestion", which).await;
            let detail = &read["result"];
            assert_eq!(detail["text"], "Use pnpm", "{read}");
            assert_eq!(detail["edits"][0]["path"], "AGENTS.md", "{read}");
            let untrusted = json!({"cwd": other_project, "id": "1"});
            let read = other.call("reflection.suggestion", untrusted).await;
            assert_eq!(read["error"]["data"]["code"], "untrusted", "{read}");

            let decide = |seen: &Value, decision: Value| json!({"cwd": project, "id": "1", "seen": seen, "decision": decision});
            let accept = json!({"do": "accept", "to": "open_files"});
            let stale = decide(&json!("something else"), accept.clone());
            let refused = other.call("reflection.decide", stale).await;
            assert!(refused["error"].is_object(), "{refused}");
            assert!(!project.join("AGENTS.md").exists());
            let done = other
                .call("reflection.decide", decide(&detail["seen"], accept))
                .await;
            assert!(done["result"].is_object(), "{done}");
            let written = fs::read_to_string(project.join("AGENTS.md")).expect("written");
            assert!(written.contains("Use pnpm"), "{written}");

            let back = decide(&json!(""), json!({"do": "take_back"}));
            let done = other.call("reflection.decide", back).await;
            assert!(done["result"].is_object(), "{done}");
            assert!(!project.join("AGENTS.md").exists());

            let config = root.join("home/.servo/config.json");
            let off = json!({"reflection": {"disabled": true}});
            fs::write(config, off.to_string()).expect("written");
            let read = other.call("reflection.read", json!({"cwds": []})).await;
            assert_eq!(read["error"]["data"]["code"], "not_available", "{read}");
        },
    );
}
