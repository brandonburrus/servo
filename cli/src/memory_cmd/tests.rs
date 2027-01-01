use std::path::Path;

use serde_json::Value;
use servo_agent_plugin_sdk::HostContext;

use super::*;

/// A Servo home with one note for every project, which holds a color code.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("temp dir");
    let notes = notes(home.path());
    std::fs::create_dir_all(&notes).expect("mkdir");
    let note = "---\nabout: Staging is on port 8443\nsaved: 2026-12-27\nby: model\n---\n\
                It moved from \u{1b}[31m8080 when the proxy was replaced.\n";
    std::fs::write(notes.join("staging-port.md"), note).expect("write");
    home
}

fn notes(home: &Path) -> std::path::PathBuf {
    home.join("plugins/memory/everywhere")
}

fn asked(home: &Path, args: MemoryArgs) -> Result<String, Fail> {
    let host = HostContext::default().with_servo_home(home);
    let memories = Memories::open(&host).expect("memories");
    let mut printed = Vec::new();
    answer(args, &memories, &mut Out::new(&mut printed))?;
    Ok(String::from_utf8(printed).expect("UTF-8"))
}

fn show(name: &str, json: bool) -> MemoryArgs {
    MemoryArgs::Show {
        name: name.to_owned(),
        everywhere: false,
        json,
    }
}

fn search(text: &str, json: bool) -> MemoryArgs {
    MemoryArgs::Search {
        text: text.to_owned(),
        json,
    }
}

fn rm(name: &str, json: bool) -> MemoryArgs {
    MemoryArgs::Rm {
        name: name.to_owned(),
        everywhere: true,
        json,
    }
}

#[test]
fn a_note_is_listed_shown_found_and_removed() {
    let home = home();
    let asked = |args| asked(home.path(), args).expect("an answer");

    let listed = asked(MemoryArgs::Ls { json: false });
    for part in ["staging-port", "every project", "2026-12-27", "port 8443"] {
        assert!(listed.contains(part), "{part} in {listed}");
    }
    let shown = asked(show("staging-port", false));
    assert!(shown.contains("8080 when the proxy"), "{shown}");
    assert!(!shown.contains('\u{1b}'), "{shown:?}");
    assert!(asked(search("proxy", false)).contains("staging-port"));
    assert_eq!(asked(search("balancer", false)), "no memory has balancer\n");

    let removed = asked(rm("staging-port", false));
    assert!(removed.starts_with("removed staging-port; "), "{removed}");
    assert!(!notes(home.path()).join("staging-port.md").exists());
    assert_eq!(asked(MemoryArgs::Ls { json: false }), "no memories yet\n");
}

#[test]
fn json_is_one_versioned_object() {
    let home = home();
    let asked = |args| {
        let printed = asked(home.path(), args).expect("an answer");
        let value: Value = serde_json::from_str(&printed).expect("JSON");
        assert_eq!(value["schema_version"], 1);
        value
    };
    let name = "staging-port";
    assert_eq!(
        asked(MemoryArgs::Ls { json: true })["memories"][0]["name"],
        name
    );
    assert_eq!(asked(show(name, true))["memory"]["name"], name);
    assert_eq!(asked(search("proxy", true))["memories"][0]["name"], name);
    assert_eq!(
        asked(search("balancer", true))["memories"],
        serde_json::json!([])
    );
    assert_eq!(asked(rm(name, true))["removed"]["name"], name);
}

#[test]
fn a_name_that_is_not_there_says_where_to_look() {
    let home = home();
    for args in [show("production-port", false), rm("production-port", true)] {
        let fail = asked(home.path(), args).expect_err("no such memory");
        let said = format!("{fail:?}");
        assert!(said.contains("no memory called production-port"), "{said}");
        assert!(said.contains("servo memory ls"), "{said}");
    }
}

#[test]
fn notes_that_cannot_be_read_are_no_empty_list() {
    let home = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(home.path().join("plugins/memory")).expect("mkdir");
    std::fs::write(notes(home.path()), "a file").expect("write");
    let fail = asked(home.path(), MemoryArgs::Ls { json: false }).expect_err("unreadable");
    assert!(format!("{fail:?}").contains("plugins/memory"), "{fail:?}");
}
