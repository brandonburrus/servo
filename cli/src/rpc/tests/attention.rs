use std::fs;

use super::settings::trusted;
use super::*;

/// What the plugins keep while something waits for the owner.
#[test]
fn an_app_learns_how_much_waits_for_the_owner() {
    at_home(
        "rpc::tests::attention::an_app_learns_how_much_waits_for_the_owner",
        |root| async move {
            let (project, _) = trusted(&root);
            let config = root.join("home/.servo/config.json");
            let on = json!({"reflection": {"auto": true}});
            fs::write(&config, on.to_string()).expect("written");
            let project = project.canonicalize().expect("it is there");
            let mut other = Other::greeting(&app(&root)).await;
            let asked = json!({"cwd": project});
            let read = other.call("attention.read", asked.clone()).await;
            let none = json!({"memories": 0, "suggestions": 0});
            assert_eq!(read["result"], none, "{read}");

            let kept = root.join("home/.servo/plugins");
            let waiting = kept.join("memory/everywhere/waiting");
            fs::create_dir_all(&waiting).expect("made");
            let change = json!({"file": "---\nabout: A fact\n---\n", "by": "model", "at": 1});
            fs::write(waiting.join("a.json"), change.to_string()).expect("written");
            let suggested = |state: &str| {
                let does =
                    json!({"line": {"line": "Use pnpm", "folder": null, "instead_of": null}});
                json!({"id": "1", "session": "", "at": 1, "does": does, "rank": 0, "state": state})
            };
            let all = json!({"projects": {project.to_str().expect("UTF-8"): [suggested("waits"), suggested("declined")]}});
            fs::create_dir_all(kept.join("reflection")).expect("made");
            fs::write(kept.join("reflection/suggestions.json"), all.to_string()).expect("written");

            let read = other.call("attention.read", asked.clone()).await;
            let some = json!({"memories": 1, "suggestions": 1});
            assert_eq!(read["result"], some, "{read}");
            let read = other.call("attention.read", json!({})).await;
            let everywhere = json!({"memories": 1, "suggestions": 0});
            assert_eq!(read["result"], everywhere, "{read}");

            let off = json!({"memory": {"disabled": true}, "reflection": {"auto": false}});
            fs::write(&config, off.to_string()).expect("written");
            let read = other.call("attention.read", asked).await;
            assert_eq!(read["result"], none, "{read}");
        },
    );
}
