use super::*;

/// What a session shows needs a sandbox, and none of this does.
#[test]
fn an_app_lists_and_removes_the_widgets_of_the_owner() {
    at_home(
        "rpc::tests::widgets::an_app_lists_and_removes_the_widgets_of_the_owner",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let listed = other.call("widgets.list", json!({})).await;
            assert_eq!(listed["result"]["widgets"], json!([]), "{listed}");

            let at = root.join("home/.servo/widgets/clock");
            std::fs::create_dir_all(&at).expect("a folder");
            let about = "The time, ghp_0123456789abcdefghijABCDEFGHIJ012345";
            let manifest = json!({"about": about, "run": ["sh", "main.sh"], "line": "top"});
            std::fs::write(at.join("widget.json"), manifest.to_string()).expect("written");
            let listed = other.call("widgets.list", json!({})).await;
            let clock = &listed["result"]["widgets"][0];
            assert_eq!(clock["state"], "new", "{listed}");
            assert!(!listed.to_string().contains("ghp_"), "{listed}");

            let unseen = json!({"name": "clock", "digest": "0"});
            let refused = other.call("widgets.turn_on", unseen).await;
            let message = refused["error"]["message"].as_str().expect("a refusal");
            assert!(message.contains("changed since you looked"), "{refused}");
            assert!(!message.starts_with("Invalid"), "{refused}");
            let on = json!({"name": "clock", "on": true});
            let refused = other.call("widgets.set", on).await;
            assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");

            let removed = other.call("widgets.remove", json!({"name": "clock"})).await;
            assert_eq!(removed["result"], json!({}), "{removed}");
            assert!(!at.exists());
            let refused = other
                .call("widgets.remove", json!({"name": "../sessions"}))
                .await;
            assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");
        },
    );
}

#[test]
fn an_app_hears_when_widgets_are_turned_off() {
    at_home(
        "rpc::tests::widgets::an_app_hears_when_widgets_are_turned_off",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let off = json!({"key": "widgets.disabled", "value": true, "scope": "user"});
            let set = other.call("config.set", off).await;
            assert!(set.get("error").is_none(), "{set}");
            let refused = other.call("widgets.list", json!({})).await;
            assert_eq!(
                refused["error"]["data"]["code"], "not_available",
                "{refused}"
            );
        },
    );
}
