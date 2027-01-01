use servo_agent_plugin_sdk::SecretEntry;

use super::*;

/// A keychain that holds so many entries and no more.
struct Keychain(Mutex<BTreeMap<String, String>>, usize);

impl Keychain {
    fn holding(names: &[&str], most: usize) -> Self {
        let held = names.iter().map(|name| ((*name).to_owned(), String::new()));
        Self(Mutex::new(held.collect()), most)
    }

    fn names(&self) -> Vec<String> {
        self.0.lock().unwrap().keys().cloned().collect()
    }
}

impl SecretStore for Keychain {
    fn id(&self) -> &str {
        "test"
    }

    fn get(&self, name: &str) -> servo_agent_plugin_sdk::Result<Option<SecretValue>> {
        let held = self.0.lock().unwrap().get(name).cloned();
        Ok(held.map(SecretValue::new))
    }

    fn set(&self, name: &str, value: &SecretValue) -> servo_agent_plugin_sdk::Result<()> {
        let mut held = self.0.lock().unwrap();
        if held.len() == self.1 {
            return Err(Error::Other("it is full".into()));
        }
        held.insert(name.to_owned(), value.expose_secret().to_owned());
        Ok(())
    }

    fn remove(&self, name: &str) -> servo_agent_plugin_sdk::Result<bool> {
        Ok(self.0.lock().unwrap().remove(name).is_some())
    }

    fn list(&self) -> servo_agent_plugin_sdk::Result<Vec<SecretEntry>> {
        Ok(self.names().into_iter().map(SecretEntry::new).collect())
    }
}

fn given() -> Value {
    json!({
        "type": "http", "url": "https://mcp.example/",
        "headers": {"X-Key": {"given": "k-1"}, "X-Plain": "yes", "X-Kept": {"secret": "mine"}},
        "oauth": {"client_id": "me", "client_secret": {"given": "s-1"}},
    })
}

#[test]
fn a_given_value_goes_to_the_keychain_under_a_name_that_is_free() {
    let taken = "mcp-servers/docs/headers/X-Key";
    let store = Keychain::holding(&[taken], 9);
    let mut def = given();
    let kept = keep(&store, "docs", &mut def).expect("kept");
    assert_eq!(
        def["headers"],
        json!({
            "X-Key": {"secret": "mcp-servers/docs/headers/X-Key-2"},
            "X-Plain": "yes", "X-Kept": {"secret": "mine"},
        })
    );
    assert!(read("docs", &def).is_ok());
    let key = store.get("mcp-servers/docs/headers/X-Key-2").expect("read");
    assert_eq!(key.expect("there").expose_secret(), "k-1");
    // What the owner stored by themselves is theirs.
    assert_eq!(ours(&def, "docs"), kept);
    forget(&store, &kept);
    assert_eq!(store.names(), [taken]);
}

#[test]
fn a_keychain_that_takes_only_some_is_left_as_it_was() {
    let store = Keychain::holding(&["other"], 2);
    assert!(keep(&store, "docs", &mut given()).is_err());
    assert_eq!(store.names(), ["other"]);
}

#[test]
fn what_was_hidden_from_an_app_is_kept_when_it_comes_back() {
    let has =
        json!({"command": "x", "args": ["--key", "sk-1", "a"], "env": {"A": "sk-1", "B": "b"}});
    let shown = json!({
        "command": "x", "args": ["--key", "[redacted]", "a"],
        "env": {"A": "[redacted]", "B": "b"},
    });
    let mut sent = shown.clone();
    sent["env"]["B"] = json!("c");
    put_back(&mut sent, &shown, &has);
    assert_eq!(sent["args"], has["args"]);
    assert_eq!(sent["env"], json!({"A": "sk-1", "B": "c"}));
    assert!(!holds_hidden(&sent));

    // In another place nobody knows what it stood for.
    let mut moved = json!({"command": "x", "env": {"C": "[redacted]"}});
    put_back(&mut moved, &shown, &has);
    assert!(holds_hidden(&moved));
    let refused = unhide(
        &mut moved,
        &Resolved::default(),
        "x",
        ConfigScope::User,
        &RedactionBoundary::default(),
    );
    assert!(refused.is_err());
}
