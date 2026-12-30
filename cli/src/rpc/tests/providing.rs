use super::*;
use crate::host::tests::at_home_with;
use crate::providers::admin::tests::provider;

#[test]
fn an_app_sets_a_provider_up_and_chooses_a_model() {
    at_home_with(
        "rpc::tests::providing::an_app_sets_a_provider_up_and_chooses_a_model",
        &[("GOOD", "good"), ("BAD", "bad")],
        |root| async move {
            let config = root.join("home/.servo/config.json");
            std::fs::write(&config, "{}").expect("written");
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("providers.list", json!({})).await;
            assert_eq!(
                listed["result"],
                json!({"providers": [], "needs_setup": true})
            );
            let models = other.call("models.list", json!({})).await;
            assert_eq!(models["result"]["providers"], json!([]), "{models}");
            let choices = other.call("providers.presets", json!({})).await;
            let first = &choices["result"]["providers"][0];
            assert_eq!(first["preset"], "anthropic", "{choices}");

            let mut setup = json!({
                "name": "work", "api": "chat_completions", "base_url": provider(),
                "key": {"env": "BAD"},
            });
            let refused = other.call("providers.check", setup.clone()).await;
            let hint = &refused["error"]["data"]["hint"];
            assert_eq!(hint, "check the key in $BAD", "{refused}");
            let keyless = json!({
                "name": "work", "preset": "llamacpp", "base_url": setup["base_url"], "key": "none",
            });
            let refused = other.call("providers.check", keyless).await;
            let hint = &refused["error"]["data"]["hint"];
            let paste = "the server wants a key: paste one, or name the variable that holds it";
            assert_eq!(hint, paste, "{refused}");
            setup["key"] = json!({"env": "GOOD"});
            let checked = other.call("providers.check", setup.clone()).await;
            assert_eq!(checked["result"]["models"][1]["id"], "small", "{checked}");
            setup["default_model"] = json!("small");
            let added = other.call("providers.add", setup.clone()).await;
            assert_eq!(added["result"]["name"], "work", "{added}");
            let again = other.call("providers.add", setup).await;
            assert!(again.get("error").is_some(), "{again}");

            let listed = other.call("providers.list", json!({"cwd": root})).await;
            assert_eq!(listed["result"]["needs_setup"], false, "{listed}");
            let work = &listed["result"]["providers"][0];
            assert_eq!(work["default_model"], "small", "{listed}");
            let chosen = json!({"model": "work/large"});
            let chosen = other.call("models.set_default", chosen).await;
            assert_eq!(chosen["result"]["path"], json!(config), "{chosen}");
            let models = other.call("models.list", json!({"refresh": true})).await;
            assert_eq!(models["result"]["default"], "work/large", "{models}");
            let said = other.call("providers.test", json!({"name": "work"})).await;
            let said = said["result"]["markdown"]
                .as_str()
                .expect("text")
                .to_owned();
            assert!(said.starts_with("work lists 2 models"), "{said}");
            let used = other
                .call("providers.remove", json!({"name": "work"}))
                .await;
            assert!(used.get("error").is_some(), "{used}");
            let half = other.call("models.list", json!({"cwd": "here"})).await;
            assert!(half.get("error").is_some(), "{half}");
        },
    );
}

#[test]
fn an_answer_never_repeats_a_key() {
    at_home(
        "rpc::tests::providing::an_answer_never_repeats_a_key",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            for method in ["providers.check", "providers.add", "providers.set_key"] {
                for key in [
                    json!("sk-1234"),
                    json!({"sk-1234": 1}),
                    json!({"given": ["sk-1234"]}),
                ] {
                    let setup = json!({"name": "a", "preset": "openai", "key": key});
                    let refused = other.call(method, setup).await;
                    assert!(refused.get("error").is_some(), "{refused}");
                    assert!(!refused.to_string().contains("sk-1234"), "{refused}");
                }
                // One that could be read, for a provider that there is none of.
                let setup = json!({"name": "a", "preset": "nobody", "key": {"given": "sk-1234"}});
                let refused = other.call(method, setup).await;
                assert!(refused.get("error").is_some(), "{refused}");
                assert!(!refused.to_string().contains("sk-1234"), "{refused}");
            }
        },
    );
}

#[test]
fn an_app_learns_who_can_check_commands_and_changes_a_key() {
    at_home_with(
        "rpc::tests::providing::an_app_learns_who_can_check_commands_and_changes_a_key",
        &[("GOOD", "good"), ("BAD", "bad"), ("ALSO", "good")],
        |root| async move {
            let config = root.join("home/.servo/config.json");
            std::fs::write(&config, "{}").expect("written");
            let mut other = Other::greeting(&app(&root)).await;
            let setup = json!({
                "name": "work", "api": "chat_completions", "base_url": provider(),
                "key": {"env": "GOOD"}, "default_model": "small",
            });
            let first = json!({"setup": setup});
            let offered = other.call("providers.reviewers", first.clone()).await;
            let choices = offered["result"]["choices"].as_array().expect("some");
            assert_eq!(choices[0]["model"], "work/small", "{offered}");
            assert_eq!(choices[0]["fallback"], true, "{offered}");
            let jev = choices.last().expect("one");
            assert_eq!(jev["new_to"], json!(["TypeSafe"]), "{offered}");
            assert_eq!(jev["setup"]["preset"], "typesafe", "{offered}");
            let before = std::fs::read_to_string(&config).expect("read");
            assert_eq!(before, "{}", "it writes nothing");

            let added = other.call("providers.add", setup).await;
            assert_eq!(added["result"]["name"], "work", "{added}");
            let offered = other.call("providers.reviewers", json!({})).await;
            let choices = offered["result"]["choices"].as_array().expect("some");
            assert!(choices.iter().any(|one| one["model"] == "work/small"));

            let source = || {
                let text = std::fs::read_to_string(&config).expect("read");
                let config: Value = serde_json::from_str(&text).expect("JSON");
                config["providers"]["work"]["api_key_env"].clone()
            };
            for (name, key) in [
                ("work", json!({"env": "BAD"})),
                ("work", json!({"env": "NOT_THERE"})),
                ("work", json!("none")),
                ("nobody", json!({"env": "GOOD"})),
            ] {
                let asked = json!({"name": name, "key": key});
                let refused = other.call("providers.set_key", asked).await;
                assert!(refused.get("error").is_some(), "{refused}");
                assert_eq!(source(), "GOOD", "{refused}");
            }
            let asked = json!({"name": "work", "key": {"env": "ALSO"}});
            let changed = other.call("providers.set_key", asked).await;
            assert_eq!(changed["result"]["models"], json!([]), "{changed}");
            assert_eq!(source(), "ALSO");
        },
    );
}
