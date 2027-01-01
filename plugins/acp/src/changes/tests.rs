use serde_json::{Value, json};

use super::*;

fn set(files: Value) -> ChangeSet {
    let view = json!({"kind": "one_turn", "turn_id": "t1"});
    let view = serde_json::from_value::<servo_agent_plugin_sdk::changes::ChangeView>(view);
    let files = serde_json::from_value(files).expect("they are files");
    let mut set = ChangeSet::new(view.expect("a view"), "What it changed", files);
    set.root = Some("/p".into());
    set
}

fn file(path: &str, status: &str) -> Value {
    json!({"path": path, "status": status, "sizes": [1, 2], "content": ["a", "b"]})
}

fn hunks() -> Option<FileDiff> {
    let line = |side: LineSide, text: &str| json!({"side": side, "text": text});
    let mut last = line(LineSide::After, "end");
    last["unended"] = json!(true);
    let lines = json!([
        line(LineSide::Both, "same"),
        line(LineSide::Before, "old"),
        line(LineSide::After, "new"),
        last,
    ]);
    let hunk = json!({"before": 3, "after": 4, "lines": lines});
    let hunk = serde_json::from_value(hunk).expect("a hunk");
    Some(FileDiff::Hunks { hunks: vec![hunk] })
}

#[test]
fn each_hunk_is_a_diff_of_its_file() {
    let set = set(json!([file("a.rs", "modified"), file("b.rs", "added")]));
    let entry = json!(entry("t1", &set, &[hunks(), hunks()]));
    assert_eq!(entry["title"], "Changed 2 files");
    assert_eq!(entry["toolCallId"], "changes-t1");
    let diff = &entry["content"][0];
    assert_eq!(diff["path"], "/p/a.rs");
    assert_eq!(diff["oldText"], "same\nold\n");
    assert_eq!(diff["newText"], "same\nnew\nend");
    assert_eq!(entry["content"][1].get("oldText"), None);
    assert_eq!(entry["locations"][0], json!({"path": "/p/a.rs", "line": 4}));
}

#[test]
fn a_file_without_lines_is_named() {
    let mut renamed = file("new.rs", "renamed");
    renamed["renamed_from"] = json!("old.rs");
    let mut set = set(json!([
        file("gone.rs", "deleted"),
        file("cat.png", "added"),
        file("lfs.bin", "modified"),
        file("big.txt", "modified"),
        renamed,
    ]));
    set.notes = vec!["The end of the turn was *not* seen.".to_owned()];
    let diffs = [
        None,
        Some(FileDiff::Binary),
        Some(FileDiff::Filtered),
        Some(FileDiff::TooLarge),
        Some(FileDiff::Hunks { hunks: Vec::new() }),
    ];
    let entry = json!(entry("t1", &set, &diffs));
    let named = [
        "- `gone.rs` deleted",
        "- `cat.png` added, not text",
        "- `lfs.bin` changed, kept by a Git filter",
        "- `big.txt` changed, too large to show",
        "- `new.rs` renamed from `old.rs`",
    ];
    assert_eq!(entry["content"][0]["content"]["text"], named.join("\n"));
    assert!(entry["content"][1].to_string().contains("not"));
    // There is nothing to open where a file was.
    assert_eq!(entry["locations"].as_array().map(Vec::len), Some(4));
}

#[test]
fn a_renamed_file_with_changes_says_what_it_was() {
    let mut renamed = file("new.rs", "renamed");
    renamed["renamed_from"] = json!("old.rs");
    let entry = json!(entry("t1", &set(json!([renamed])), &[hunks()]));
    assert_eq!(entry["title"], "Changed 1 file");
    let content = entry["content"].to_string();
    assert!(content.contains("`new.rs` was `old.rs`"), "{content}");
}
