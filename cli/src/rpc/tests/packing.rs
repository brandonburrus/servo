use super::*;

#[test]
fn an_app_finds_approves_changes_and_removes_an_agent_plugin() {
    at_home(
        "rpc::tests::packing::an_app_finds_approves_changes_and_removes_an_agent_plugin",
        |root| async move {
            let write = |path: &str, text: &str| {
                let file = root.join(path);
                std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
                std::fs::write(file, text).expect("written");
            };
            let manifest = |version: &str| format!(r#"{{"name":"demo","version":"{version}"}}"#);
            write("demo/.claude-plugin/plugin.json", &manifest("1.0"));
            write("demo/skills/a/SKILL.md", "a");
            write(
                "demo/.mcp.json",
                r#"{"db":{"command":"db","args":["${TOKEN}"]}}"#,
            );
            let mut other = Other::greeting(&app(&root)).await;

            let find = json!({"source": "./demo", "cwd": root});
            let found = other.call("packages.find", find).await;
            let found = &found["result"];
            assert_eq!(found["kind"], "one", "{found}");
            assert_eq!(found["about"]["name"], "demo", "{found}");
            assert_eq!(found["about"]["runs"][0]["command"], "mcp-demo-db");
            let listed = other.call("packages.list", json!({})).await;
            assert_eq!(listed["result"], json!({"packages": []}), "only looked at");

            let approve = json!({"seen": found["seen"]});
            let approved = other.call("packages.approve", approve.clone()).await;
            assert_eq!(approved["result"], json!({}), "{approved}");
            let again = other.call("packages.approve", approve).await;
            assert_eq!(again["error"]["data"]["code"], "changed", "{again}");
            let listed = other.call("packages.list", json!({})).await;
            let demo = &listed["result"]["packages"][0];
            assert_eq!(demo["state"], "on", "{demo}");
            assert_eq!(demo["missing"], json!(["TOKEN"]), "{demo}");

            for setting in [
                json!({"enabled": false}),
                json!({"variable": {"name": "TOKEN", "from": {"secret": "tracker"}}}),
            ] {
                let set = json!({"name": "demo", "setting": setting});
                let set = other.call("packages.set", set).await;
                assert_eq!(set["result"], json!({}), "{set}");
            }
            let by_hand = json!({"variable": {"name": "TOKEN", "from": "settings"}});
            let by_hand = json!({"name": "demo", "setting": by_hand});
            let refused = other.call("packages.set", by_hand).await;
            assert!(refused.get("error").is_some(), "{refused}");
            let listed = other.call("packages.list", json!({})).await;
            let demo = &listed["result"]["packages"][0];
            assert_eq!(demo["state"], "off", "{demo}");
            assert_eq!(
                demo["about"]["variables"][0]["given"],
                json!({"secret": "tracker"})
            );

            let update = json!({"name": "demo"});
            let current = other.call("packages.find_update", update.clone()).await;
            assert_eq!(current["result"], json!({"kind": "current"}));
            write("demo/.claude-plugin/plugin.json", &manifest("1.1"));
            let ready = other.call("packages.find_update", update).await;
            let ready = &ready["result"];
            assert_eq!(ready["kind"], "ready", "{ready}");
            assert_eq!(ready["difference"]["before"]["version"], "1.0", "{ready}");
            let unnamed = json!({"seen": ready["seen"], "variables": ["HOME"]});
            let refused = other.call("packages.approve", unnamed).await;
            assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");

            let removed = other.call("packages.remove", json!({"name": "demo"})).await;
            assert_eq!(removed["result"], json!({}), "{removed}");
            let listed = other.call("packages.list", json!({})).await;
            assert_eq!(listed["result"], json!({"packages": []}));
        },
    );
}

#[test]
fn only_the_last_few_that_were_found_can_be_approved() {
    at_home(
        "rpc::tests::packing::only_the_last_few_that_were_found_can_be_approved",
        |root| async move {
            std::fs::create_dir_all(root.join("demo/skills/a")).expect("made");
            std::fs::write(root.join("demo/skills/a/SKILL.md"), "a").expect("written");
            let mut other = Other::greeting(&app(&root)).await;
            let mut seen = Vec::new();
            for _ in 0..9 {
                let find = json!({"source": "./demo", "cwd": root});
                let found = other.call("packages.find", find).await;
                seen.push(found["result"]["seen"].clone());
            }
            let first = other
                .call("packages.approve", json!({"seen": seen[0]}))
                .await;
            assert_eq!(first["error"]["data"]["code"], "changed", "{first}");
            let last = other
                .call("packages.approve", json!({"seen": seen[8]}))
                .await;
            assert_eq!(last["result"], json!({}), "{last}");
        },
    );
}
