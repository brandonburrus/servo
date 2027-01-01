use std::fs;

use super::settings::trusted;
use super::*;

#[test]
fn an_app_lists_memories_and_decides_on_them() {
    at_home(
        "rpc::tests::memories::an_app_lists_memories_and_decides_on_them",
        |root| async move {
            let (project, _) = trusted(&root);
            let project = project.canonicalize().expect("it is there");
            let waiting = root.join("home/.servo/plugins/memory/everywhere/waiting");
            fs::create_dir_all(&waiting).expect("made");
            let change = json!({"file": "---\nabout: Times are in UTC\n---\nThe page turns them.\n", "by": "model", "at": 1});
            fs::write(waiting.join("times.json"), change.to_string()).expect("written");

            let mut other = Other::greeting(&app(&root)).await;
            let asked = json!({"cwds": [project]});
            let read = other.call("memories.list", asked.clone()).await;
            let waits = &read["result"]["waiting"][0];
            assert_eq!(waits["memory"]["about"], "Times are in UTC", "{read}");
            let change = |name: &Value, seen: &Value, to: Value| json!({"cwd": project, "name": name, "everywhere": true, "seen": seen, "to": to});
            let memory = &waits["memory"];
            let approve = change(&memory["name"], &memory["seen"], json!({"do": "approve"}));
            let done = other.call("memories.change", approve).await;
            assert!(done["result"].is_object(), "{done}");

            let read = other.call("memories.list", asked.clone()).await;
            assert_eq!(read["result"]["waiting"], json!([]), "{read}");
            let memory = &read["result"]["memories"][0];
            assert_eq!(memory["details"], "The page turns them.", "{read}");
            let remove = json!({"do": "remove"});
            let stale = change(&memory["name"], &json!("other"), remove.clone());
            let refused = other.call("memories.change", stale).await;
            assert!(refused["error"].is_object(), "{refused}");
            let done = other
                .call(
                    "memories.change",
                    change(&memory["name"], &memory["seen"], remove),
                )
                .await;
            assert!(done["result"].is_object(), "{done}");
            let read = other.call("memories.list", asked).await;
            assert_eq!(read["result"]["memories"], json!([]), "{read}");

            let config = root.join("home/.servo/config.json");
            let off = json!({"memory": {"disabled": true}});
            fs::write(config, off.to_string()).expect("written");
            let read = other.call("memories.list", json!({"cwds": []})).await;
            assert_eq!(read["error"]["data"]["code"], "not_available", "{read}");
        },
    );
}
