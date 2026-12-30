use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Value, json};
use servo_agent_core::Sources;
use servo_agent_sdk::{ImportRow, SecretEntry, SecretStore, SecretValue};

use super::*;

/// A keychain in memory.
#[derive(Default)]
struct Keychain {
    values: Mutex<BTreeMap<String, String>>,
    locked: bool,
    /// How many values it takes before it fails.
    room: Option<usize>,
}

impl SecretStore for Keychain {
    fn id(&self) -> &str {
        "memory"
    }

    fn get(&self, name: &str) -> Result<Option<SecretValue>> {
        if self.locked {
            return Err(servo_agent_sdk::Error::Other("it is locked".to_owned()));
        }
        let values = self.values.lock().unwrap();
        Ok(values.get(name).map(SecretValue::new))
    }

    fn set(&self, name: &str, value: &SecretValue) -> Result<()> {
        let mut values = self.values.lock().unwrap();
        if self.room.is_some_and(|room| values.len() >= room) {
            return Err(servo_agent_sdk::Error::Other("it is full".to_owned()));
        }
        values.insert(name.to_owned(), value.expose_secret().to_owned());
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<bool> {
        Ok(self.values.lock().unwrap().remove(name).is_some())
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        let values = self.values.lock().unwrap();
        Ok(values
            .keys()
            .map(|name| SecretEntry::new(name.clone()))
            .collect())
    }
}

/// A person's home folder.
struct Home {
    dir: tempfile::TempDir,
    keychain: Arc<Keychain>,
}

const DAY: jiff::civil::Date = jiff::civil::date(2026, 12, 30);
const LATER: jiff::civil::Date = jiff::civil::date(2027, 1, 9);
const KEY: &str = "not-a-real-key-123";

impl Home {
    fn with(files: &[(&str, &str)]) -> Self {
        let home = Self {
            dir: tempfile::tempdir().unwrap(),
            keychain: Arc::default(),
        };
        for (path, text) in files {
            home.write(path, text);
        }
        home
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.at(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.at(path)).unwrap_or_default()
    }

    fn config(&self) -> Value {
        serde_json::from_str(&self.read(".servo/config.json")).unwrap_or_default()
    }

    fn places(&self) -> Places {
        let home = self.dir.path();
        let servo_home = home.join(".servo");
        Places {
            sources: Sources::new(home.join("work"))
                .with_user_config(servo_home.join("config.json"))
                .with_env("HOME", home.to_str().unwrap())
                .with_env("SERVO_HOME", servo_home.to_str().unwrap()),
            home: home.to_path_buf(),
            servo_home,
            store: Some(Arc::clone(&self.keychain) as Arc<dyn SecretStore>),
        }
    }

    fn offer(&self, only: Option<&str>, day: jiff::civil::Date) -> Offer {
        offer(self.places(), only, day)
            .map_err(|fail| fail.message().to_owned())
            .unwrap()
    }

    /// Bring what is ticked, and say where it went.
    fn bring(&self, day: jiff::civil::Date) -> servo_agent_sdk::ImportReport {
        let offer = self.offer(None, day);
        writing::bring(&offer, &offer.picked(&ticked(&offer)))
            .map_err(|fail| fail.message().to_owned())
            .unwrap()
    }

    /// Every file there is, with its text.
    fn files(&self) -> BTreeMap<PathBuf, String> {
        let mut files = BTreeMap::new();
        let mut folders = vec![self.dir.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                match path.is_dir() {
                    true => folders.push(path),
                    false => {
                        let text = std::fs::read_to_string(&path).unwrap();
                        files.insert(path, text);
                    }
                }
            }
        }
        files
    }
}

fn ticked(offer: &Offer) -> Vec<usize> {
    let rows = offer.rows.iter().enumerate();
    rows.filter(|(_, row)| row.state == ImportState::Ticked)
        .map(|(at, _)| at)
        .collect()
}

fn row<'a>(offer: &'a Offer, under: &str, name: &str) -> &'a ImportRow {
    let mut rows = offer.rows.iter();
    let found = rows.find(|row| row.under == under && row.name == name);
    found.unwrap_or_else(|| panic!("no {name} of {under} in\n{}", printed(offer)))
}

const CLAUDE: [(&str, &str); 3] = [
    (".claude/CLAUDE.md", "Prefer small commits.\n"),
    (
        ".claude.json",
        r#"{"mcpServers": {
            "tracker": {"type": "http", "url": "https://mcp.example.com/mcp",
                "headers": {"Authorization": "Bearer not-a-real-key-123"}},
            "files": {"command": "files-mcp", "env": {"ROOT": "${HOME}"}}
        }}"#,
    ),
    (
        ".claude/settings.json",
        r#"{"permissions": {"allow": ["Bash(npm test:*)"], "deny": ["Bash(git push:*)"],
            "ask": ["Bash(cargo publish *)"]}}"#,
    ),
];

#[test]
fn what_is_ticked_goes_to_the_three_places_and_nothing_else_changes() {
    let home = Home::with(&CLAUDE);
    home.write(".servo/AGENTS.md", "Mine.\n");
    home.write(
        ".servo/config.json",
        "{\n  // My own words.\n  \"mcp\": {}\n}\n",
    );
    let before = home.files();
    let offer = home.offer(None, DAY);
    assert_eq!(home.files(), before, "a look writes nothing");

    let allowed = row(&offer, "Claude Code", "1 allowed command");
    assert_eq!(allowed.state, ImportState::Unticked);
    let servers = row(&offer, "Claude Code", "2 MCP servers");
    assert!(
        servers.details[0].contains("1 value goes to the keychain"),
        "{servers:?}"
    );
    assert!(!printed(&offer).contains(KEY));

    let report = home.bring(DAY);
    assert_eq!(report.brought, 4);
    assert!(!report.text().contains(KEY));
    insta::assert_snapshot!(report.text());

    let config = home.read(".servo/config.json");
    assert!(config.contains("// My own words."), "{config}");
    assert!(!config.contains(KEY), "{config}");
    let read = servo_agent_core::parse_jsonc(&config).unwrap().unwrap();
    assert_eq!(
        read["permissions"]["commands"],
        json!({ "cargo publish": "ask", "git push": "deny" })
    );
    let tracker = &read["mcp"]["servers"]["tracker"]["headers"]["Authorization"];
    assert_eq!(*tracker, json!({ "secret": "tracker/authorization" }));
    let kept = home.keychain.values.lock().unwrap().clone();
    let bearer = format!("Bearer {KEY}");
    assert_eq!(
        kept,
        BTreeMap::from([("tracker/authorization".to_owned(), bearer)])
    );
    assert_eq!(
        home.read(".servo/AGENTS.md"),
        "Mine.\n\n<!-- From Claude Code (~/.claude/CLAUDE.md), imported on 2026-12-30 -->\n\n\
         Prefer small commits.\n\n<!-- End of what came from Claude Code -->\n"
    );
    assert!(!home.read(".servo/imports.json").contains(KEY));
    for (file, text) in before {
        if !file.starts_with(home.at(".servo")) {
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "{file:?}");
        }
    }
}

#[test]
fn a_server_with_keys_needs_a_keychain_and_another_may_take_its_name() {
    let mut home = Home::with(&CLAUDE);
    home.write(
        ".codex/config.toml",
        "[mcp_servers.tracker]\nurl = \"https://mcp.example.com/mcp\"\n\
         bearer_token_env_var = \"TRACKER\"\n",
    );
    home.keychain = Arc::new(Keychain {
        locked: true,
        ..Keychain::default()
    });
    let offer = home.offer(None, DAY);
    let text = printed(&offer);
    assert!(
        text.contains("tracker  there is no keychain for its keys"),
        "{text}"
    );
    assert_eq!(
        row(&offer, "Codex", "1 MCP server").state,
        ImportState::Ticked
    );
    home.bring(DAY);
    let servers = &home.config()["mcp"]["servers"];
    assert_eq!(
        servers["tracker"]["headers"]["Authorization"],
        "Bearer ${TRACKER}"
    );
    assert_eq!(servers["files"]["env"]["ROOT"], "${HOME}");
}

#[test]
fn a_keychain_that_fails_halfway_leaves_nothing_behind() {
    let mut home = Home::with(&[(
        ".cursor/mcp.json",
        r#"{"mcpServers": {"a": {"command": "a", "env": {"X": "one", "Y": "two"}}}}"#,
    )]);
    home.keychain = Arc::new(Keychain {
        room: Some(1),
        ..Keychain::default()
    });
    let offer = home.offer(None, DAY);
    let fail = writing::bring(&offer, &ticked(&offer)).unwrap_err();
    assert!(
        fail.hint().ends_with("nothing was written"),
        "{}",
        fail.hint()
    );
    assert!(home.keychain.values.lock().unwrap().is_empty());
    assert!(!home.at(".servo/config.json").exists());
    assert!(!home.at(".servo/imports.json").exists());
}

#[test]
fn what_servo_has_stays_and_a_secret_of_that_name_is_not_written_over() {
    let home = Home::with(&CLAUDE);
    home.write(
        ".servo/config.json",
        r#"{"mcp": {"servers": {"files": {"command": "mine"}}},
            "permissions": {"commands": {"git push": "allow"}}}"#,
    );
    let taken = SecretValue::new("mine");
    home.keychain.set("tracker/authorization", &taken).unwrap();
    let offer = home.offer(None, DAY);
    assert_eq!(
        row(&offer, "Works already", "MCP server").note,
        "in Servo already: files"
    );
    assert_eq!(
        row(&offer, "Works already", "Command rule").note,
        "in Servo already: git push"
    );
    home.bring(DAY);
    let config = home.config();
    assert_eq!(
        config["mcp"]["servers"]["files"],
        json!({ "command": "mine" })
    );
    assert_eq!(config["permissions"]["commands"]["git push"], "allow");
    let secret = &config["mcp"]["servers"]["tracker"]["headers"]["Authorization"]["secret"];
    assert_eq!(*secret, "tracker/authorization-2");
    let kept = home.keychain.values.lock().unwrap();
    assert_eq!(kept["tracker/authorization"], "mine");
}

#[test]
fn a_second_time_is_about_what_is_new() {
    let home = Home::with(&CLAUDE);
    home.bring(DAY);
    let written = home.files();
    let offer = home.offer(None, LATER);
    let said = offer.said.as_deref();
    assert_eq!(
        said,
        Some("Nothing is new since your import on December 30, 2026.")
    );
    assert!(ticked(&offer).is_empty(), "{}", printed(&offer));
    assert_eq!(home.files(), written);

    home.write(".claude/CLAUDE.md", "Prefer small commits.\nUse tabs.\n");
    home.write(".codex/AGENTS.md", "Be brief.\n");
    let offer = home.offer(None, LATER);
    let said = offer.said.as_deref();
    assert_eq!(
        said,
        Some("2 things are new since your import on December 30, 2026.")
    );
    let changed = row(&offer, "Claude Code", "Instructions");
    assert_eq!(changed.note, "1 line changed there");
    assert_eq!(changed.warning, None);
    home.bring(LATER);
    let agents = home.read(".servo/AGENTS.md");
    assert_eq!(agents.matches("From Claude Code").count(), 1, "{agents}");
    assert!(agents.contains("commits.\nUse tabs.\n"), "{agents}");
    assert!(agents.contains("From Codex (~/.codex/AGENTS.md), imported on 2027-01-09"));
}

#[test]
fn a_server_that_changed_is_told_of_for_the_tool_it_came_from() {
    let home = Home::with(&CLAUDE);
    home.write(
        ".cursor/mcp.json",
        r#"{"mcpServers": {"files": {"command": "other"}}}"#,
    );
    home.bring(DAY);
    let changed = |offer: &Offer| {
        let rows = offer
            .rows
            .iter()
            .filter(|row| row.note.ends_with("changed there"));
        rows.map(|row| row.under.clone()).collect::<Vec<_>>()
    };
    let none: [&str; 0] = [];
    assert_eq!(changed(&home.offer(None, LATER)), none);
    let newer = home
        .read(".claude.json")
        .replace("files-mcp", "files-mcp-2");
    home.write(".claude.json", &newer);
    let offer = home.offer(None, LATER);
    assert_eq!(changed(&offer), ["Claude Code"], "{}", printed(&offer));
    assert!(ticked(&offer).is_empty());
}

#[test]
fn the_persons_changes_to_what_was_copied_are_shown_before_they_go() {
    let home = Home::with(&CLAUDE);
    home.bring(DAY);
    let mine = home.read(".servo/AGENTS.md").replace("small", "tiny");
    home.write(".servo/AGENTS.md", &mine);
    // Nothing changed there, so nothing asks for the person's changes.
    assert!(ticked(&home.offer(None, LATER)).is_empty());

    home.write(".claude/CLAUDE.md", "Prefer large commits.\n");
    let offer = home.offer(None, LATER);
    let changed = row(&offer, "Claude Code", "Instructions");
    let warning = changed.warning.as_deref().unwrap_or_default();
    assert!(
        warning.starts_with("You changed the copied instructions"),
        "{warning}"
    );
    let diff = "-Prefer tiny commits.\n+Prefer large commits.\n";
    let whole = ImportWhole::Changes(diff.to_owned());
    assert_eq!(changed.whole, Some(whole));
    writing::bring(&offer, &[]).map_err(|_| ()).unwrap();
    assert_eq!(home.read(".servo/AGENTS.md"), mine, "nothing was ticked");
    home.bring(LATER);
    assert!(
        home.read(".servo/AGENTS.md")
            .contains("Prefer large commits.")
    );
}

#[test]
fn a_file_that_changed_since_the_list_was_made_is_left_alone() {
    let home = Home::with(&CLAUDE);
    let offer = home.offer(None, DAY);
    home.write(".servo/AGENTS.md", "Written meanwhile.\n");
    let at = offer.rows.iter().position(|row| row.name == "Instructions");
    let fail = writing::bring(&offer, &[at.unwrap()]).unwrap_err();
    assert!(fail.message().contains("was changed by something else"));
    assert_eq!(home.read(".servo/AGENTS.md"), "Written meanwhile.\n");

    let config = r#"{"mcp": {"servers": {"files": {"command": "mine"}}}}"#;
    home.write(".servo/config.json", config);
    let fail = writing::bring(&offer, &ticked(&offer)).unwrap_err();
    assert!(
        fail.message().contains("mcp.servers.files"),
        "{}",
        fail.message()
    );
    assert_eq!(home.read(".servo/config.json"), config);
    assert!(home.keychain.values.lock().unwrap().is_empty());
}

#[test]
fn six_tools_make_one_list_where_the_same_thing_is_there_once() {
    let home = Home::with(&CLAUDE);
    home.write(".pi/agent/AGENTS.md", "Prefer small commits.\n");
    home.write(".codex/AGENTS.md", "Be brief.\n");
    home.write(
        ".codex/config.toml",
        "[mcp_servers.files]\ncommand = \"files-mcp\"\n[mcp_servers.few]\ncommand = \"few\"\n\
         enabled_tools = [\"search\"]\n",
    );
    home.write(
        ".codex/rules/a.rules",
        "prefix_rule(pattern=[\"git\", \"push\"], decision=\"forbidden\")\n",
    );
    home.write(
        ".cursor/mcp.json",
        r#"{"mcpServers": {"files": {"command": "other"}}}"#,
    );
    home.write(".copilot/mcp-config.json", "{broken");
    home.write(".copilot/copilot-instructions.md", "Say it once.\n");
    home.write(
        ".config/opencode/opencode.jsonc",
        r#"{"mcp": {"servers": {"local": {"type": "local", "command": ["a", "b"], // mine
            "environment": {"K": "{env:KEY}"}}}},
            "permissions": [
                {"action": "shell", "resource": "rm *", "effect": "deny"},
                {"action": "shell", "resource": "git status *", "effect": "deny"},
                {"action": "shell", "resource": "git status *", "effect": "allow"}]}"#,
    );
    let offer = home.offer(None, DAY);
    insta::assert_snapshot!(printed(&offer));
    let names: Vec<&str> = offer.rows.iter().map(|row| row.under.as_str()).collect();
    let alone = |word, name: &str| {
        let offer = home.offer(Some(word), DAY);
        let tools = IMPORT_TOOLS.iter().filter(|(_, tool)| *tool != name);
        let others: Vec<_> = tools.map(|(_, tool)| *tool).collect();
        assert!(!offer.rows.is_empty(), "{word}");
        assert!(
            offer
                .rows
                .iter()
                .all(|row| !others.contains(&row.under.as_str())),
            "{word}"
        );
    };
    for (word, name) in IMPORT_TOOLS {
        assert!(
            names.contains(&name) || ["Pi", "GitHub Copilot"].contains(&name),
            "{name}"
        );
        alone(word, name);
    }
    // Both servers of one name can be chosen, and only the first of them is brought.
    let of: Vec<usize> = (0..offer.rows.len())
        .filter(|&at| offer.rows[at].one_of.is_some())
        .collect();
    assert_eq!(
        (of.len(), offer.picked(&of).len()),
        (2, 1),
        "{}",
        printed(&offer)
    );
}

#[test]
fn instructions_the_model_would_not_see_whole_are_told_of() {
    let home = Home::with(&[(".codex/AGENTS.md", &"One more line.\n".repeat(40))]);
    let offer = home.offer(None, DAY);
    assert_eq!(offer.warning(&ticked(&offer)), None);
    home.write(
        ".servo/config.json",
        r#"{"context_files": {"max_context_read_lines": 10}}"#,
    );
    let offer = home.offer(None, DAY);
    assert_eq!(
        offer.warning(&ticked(&offer)).as_deref(),
        Some("~/.servo/AGENTS.md would have 44 lines, and the model sees the first 10.")
    );
    assert_eq!(offer.warning(&[]), None);
}

#[test]
fn a_home_without_other_tools_has_nothing_to_offer() {
    let home = Home::with(&[(".bashrc", "")]);
    assert!(home.offer(None, DAY).rows.is_empty());
    assert_eq!(
        nothing(None),
        "No setup of Claude Code, Codex, Cursor, GitHub Copilot, OpenCode or Pi was found on \
         this computer."
    );
    assert_eq!(
        nothing(Some("pi")),
        "No setup of Pi was found on this computer."
    );
}

#[test]
fn a_first_setup_offers_the_tools_that_are_there_until_servo_was_used() {
    let home = Home::with(&[(".pi/agent/AGENTS.md", "x"), (".claude.json", "{}")]);
    let found = |home: &Home| tools_to_offer(&home.places());
    assert_eq!(found(&home), ["Claude Code", "Pi"]);
    home.write(".servo/imports.json", "{}");
    assert!(found(&home).is_empty(), "it was asked for already");
    let used = Home::with(&[(".claude.json", "{}"), (".servo/sessions/a/log", "")]);
    assert!(found(&used).is_empty());
    assert!(found(&Home::with(&[(".bashrc", "")])).is_empty());
}
