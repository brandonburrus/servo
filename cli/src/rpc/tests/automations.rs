use super::*;

const NEWS: &str = "---\ndescription: Read the news, ghp_0123456789abcdefghijABCDEFGHIJ012345\ncwd: \"~\"\non:\n  - cron: \"0 9 * * 1-5\"\nlimits: { tokens: 1000, day_tokens: 5000 }\n---\nRead it.\n";

/// Turning one on would install the service of whoever runs the tests.
#[test]
fn an_app_lists_reads_and_removes_the_automations_of_the_owner() {
    at_home(
        "rpc::tests::automations::an_app_lists_reads_and_removes_the_automations_of_the_owner",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("automations.list", json!({})).await;
            assert_eq!(listed["result"]["automations"], json!([]), "{listed}");

            let at = root.join("home/.servo/automations");
            std::fs::create_dir_all(&at).expect("a folder");
            std::fs::write(at.join("news.md"), NEWS).expect("written");
            let ran = other.call("automations.news", json!({})).await;
            assert_eq!(ran["result"], json!({"ran": 0, "unfinished": 0}), "{ran}");
            let listed = other.call("automations.list", json!({})).await;
            let news = &listed["result"]["automations"][0];
            assert_eq!(news["state"], "off", "{listed}");
            assert_eq!(news["trigger"], "time", "{listed}");
            assert!(!listed.to_string().contains("ghp_"), "{listed}");
            let name = json!({"name": "news"});
            let read = other.call("automations.read", name.clone()).await;
            assert_eq!(read["result"]["task"], "Read it.", "{read}");

            let on = other.call("automations.turn_on", name.clone()).await;
            let message = on["error"]["message"].as_str().expect("a refusal");
            assert!(message.contains("not what you approved"), "{on}");
            let started = other.call("automations.run", name.clone()).await;
            let message = started["error"]["message"].as_str().expect("a refusal");
            assert!(message.contains("never turned on"), "{started}");

            let away = json!({"name": "../sessions"});
            let refused = other.call("automations.remove", away).await;
            assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");
            let unknown = json!({"session": "sess_01ARZ3NDEKTSV4RRFFQ69G5FAV"});
            let of = other.call("automations.of", unknown).await;
            assert_eq!(of["result"], json!({}), "{of}");
            let removed = other.call("automations.remove", name).await;
            assert_eq!(removed["result"], json!({}), "{removed}");
            assert!(!at.join("news.md").exists());

            let asked = json!({
                "task": "Say what changed.",
                "cwd": root.join("home"),
                "start": {"is": "github", "event": "ci_failed"},
                "cost_micros": 500_000,
            });
            let refused = other.call("automations.create", asked).await;
            assert!(refused["error"]["message"].is_string(), "{refused}");
            assert_eq!(std::fs::read_dir(&at).expect("a folder").count(), 0);
        },
    );
}

#[test]
fn an_app_lists_and_reads_workflows() {
    at_home(
        "rpc::tests::automations::an_app_lists_and_reads_workflows",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let project = root.join("project");
            let text = "---\nname: look\ndescription: Look\n---\n\n# Look\n\nLook at it.\n";
            for shelf in [root.join("home/.servo"), project.join(".servo")] {
                let at = shelf.join("workflows/look");
                std::fs::create_dir_all(&at).expect("a folder");
                std::fs::write(at.join("WORKFLOW.md"), text).expect("written");
            }
            // One that is not trusted is passed over.
            let asked = json!({"cwds": [project]});
            let listed = other.call("workflows.list", asked.clone()).await;
            let found = listed["result"]["workflows"].as_array().expect("a list");
            assert_eq!(found.len(), 1, "{listed}");
            assert_eq!(found[0]["steps"], json!(["Look"]), "{listed}");
            let read = other.call("workflows.read", json!({"name": "look"})).await;
            assert_eq!(read["result"]["plan"][0]["text"], "Look at it.", "{read}");
            let theirs = json!({"name": "look", "cwd": project});
            let read = other.call("workflows.read", theirs).await;
            let folder = &read["result"]["workflow"]["folder"];
            assert_eq!(folder, "~/.servo/workflows/look", "{read}");
        },
    );
}
