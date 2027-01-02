use super::super::{NEW_CONFIG_FILE, SCHEMA_URL};
use super::*;
use serde_json::json;
use std::fs;

fn key(segments: &[&str]) -> Vec<String> {
    segments
        .iter()
        .map(|segment| (*segment).to_owned())
        .collect()
}

fn set(text: &str, path: &[&str], value: Value) -> String {
    edit_text(text, &key(path), Some(&value)).expect("the edit applies")
}

fn unset(text: &str, path: &[&str]) -> String {
    edit_text(text, &key(path), None).expect("the edit applies")
}

fn accept(_: &Value) -> Result<(), ConfigError> {
    Ok(())
}

#[test]
fn setting_a_key_keeps_every_comment_and_trailing_comma() {
    let text = "{\n  // the model\n  \"model\": { \"default\": \"a/b\", },\n  /* tui */\n  \"tui\": {\n    \"bash_verbosity\": \"command\", // level\n  },\n}\n";
    let updated = set(text, &["tui", "bash_verbosity"], json!("output"));
    assert_eq!(
        updated,
        "{\n  // the model\n  \"model\": { \"default\": \"a/b\", },\n  /* tui */\n  \"tui\": {\n    \"bash_verbosity\": \"output\", // level\n  },\n}\n"
    );
}

#[test]
fn setting_a_new_key_creates_its_parents() {
    let updated = set(
        "{\n  // keep\n}\n",
        &["providers", "openai", "base_url"],
        json!("http://x"),
    );
    assert!(updated.contains("// keep"), "{updated}");
    assert_eq!(
        files::parse_jsonc(&updated).unwrap().unwrap(),
        json!({"providers": {"openai": {"base_url": "http://x"}}})
    );
}

#[test]
fn setting_into_an_empty_text_makes_a_whole_file() {
    let updated = set("", &["tui", "bash_verbosity"], json!("output"));
    assert!(updated.ends_with('\n'), "{updated:?}");
    assert_eq!(
        files::parse_jsonc(&updated).unwrap().unwrap(),
        json!({"tui": {"bash_verbosity": "output"}})
    );
    let commented = set("// only a comment\n", &["a"], json!(1));
    assert!(commented.starts_with("// only a comment"), "{commented}");
    assert_eq!(
        files::parse_jsonc(&commented).unwrap().unwrap(),
        json!({"a": 1})
    );
}

#[test]
fn a_value_of_any_shape_is_written_and_escaped() {
    let updated = set(
        "{}",
        &["models", "gpt-4.1", "x"],
        json!({"a": [1, "q\"t", null, true]}),
    );
    assert_eq!(
        files::parse_jsonc(&updated).unwrap().unwrap(),
        json!({"models": {"gpt-4.1": {"x": {"a": [1, "q\"t", null, true]}}}})
    );
    let replaced = set(
        r#"{"bash": {"env_strip": ["A"]}}"#,
        &["bash", "env_strip"],
        json!(["B", "C"]),
    );
    assert_eq!(
        files::parse_jsonc(&replaced).unwrap().unwrap(),
        json!({"bash": {"env_strip": ["B", "C"]}})
    );
}

#[test]
fn a_property_added_inside_one_line_objects_opens_them_all() {
    let text = "{\n  \"providers\": { \"local\": { \"base_url\": \"x\", }, }, // p\n}\n";
    let updated = set(
        text,
        &["providers", "local", "models", "m", "context_window"],
        json!(9),
    );
    assert_eq!(
        updated,
        "{\n  \"providers\": {\n    \"local\": {\n      \"base_url\": \"x\",\n      \"models\": {\n        \"m\": {\n          \"context_window\": 9,\n        },\n      },\n    },\n  }, // p\n}\n"
    );
    // Replacing a value that is there keeps a one-line object on one line.
    let replaced = set("{ \"a\": { \"b\": 1 } }", &["a", "b"], json!(2));
    assert_eq!(replaced, "{ \"a\": { \"b\": 2 } }");
}

#[test]
fn a_byte_order_mark_survives_an_edit() {
    let updated = set("\u{feff}{\"a\": 1}", &["b"], json!(2));
    assert!(updated.starts_with('\u{feff}'), "{updated:?}");
    assert_eq!(
        files::parse_jsonc(&updated).unwrap().unwrap(),
        json!({"a": 1, "b": 2})
    );
}

#[test]
fn setting_under_a_scalar_is_refused_naming_it() {
    let (problem, hint) = edit_text(
        r#"{"model": "a/b"}"#,
        &key(&["model", "default"]),
        Some(&json!("x")),
    )
    .unwrap_err();
    assert!(problem.contains("model"), "{problem}");
    assert!(hint.contains("unset model"), "{hint}");
    let (problem, _) = edit_text("[1]", &key(&["a"]), Some(&json!(1))).unwrap_err();
    assert!(problem.contains("JSON object"), "{problem}");
    let (problem, _) = edit_text("{ nope", &key(&["a"]), Some(&json!(1))).unwrap_err();
    assert!(problem.contains("not valid JSONC"), "{problem}");
}

#[test]
fn removing_a_key_keeps_its_neighbours_and_their_comments() {
    let text = "{\n  // tui\n  \"tui\": {\n    \"bash_verbosity\": \"output\", // gone\n    \"transcript_verbosity\": \"full\", // kept\n  },\n}\n";
    let updated = unset(text, &["tui", "bash_verbosity"]);
    assert!(updated.contains("// tui"), "{updated}");
    assert!(updated.contains("// kept"), "{updated}");
    assert_eq!(
        files::parse_jsonc(&updated).unwrap().unwrap(),
        json!({"tui": {"transcript_verbosity": "full"}})
    );
}

#[test]
fn removing_the_last_key_of_a_block_keeps_the_block() {
    let updated = unset(
        r#"{"tui": {"bash_verbosity": "output"}}"#,
        &["tui", "bash_verbosity"],
    );
    assert_eq!(
        files::parse_jsonc(&updated).unwrap().unwrap(),
        json!({"tui": {}})
    );
}

#[test]
fn removing_a_key_that_is_not_there_leaves_the_text_alone() {
    for (text, path) in [
        (r#"{"a": 1}"#, &["b"][..]),
        (r#"{"a": 1}"#, &["a", "b"][..]),
        (r#"{"a": {"c": 1}}"#, &["a", "b"][..]),
        ("", &["a"][..]),
        ("// nothing", &["a"][..]),
    ] {
        assert_eq!(unset(text, path), text);
    }
}

#[test]
fn an_edit_writes_the_file_privately_and_reports_the_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("home/config.json");
    let edit = edit_key_if(
        &path,
        &key(&["tui", "bash_verbosity"]),
        Some(&json!("output")),
        accept,
    )
    .unwrap();
    assert!(edit.changed);
    assert_eq!(
        read(&path).unwrap().1,
        json!({"$schema": "https://getservo.dev/config.json", "tui": {"bash_verbosity": "output"}})
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let again = edit_key_if(
        &path,
        &key(&["tui", "bash_verbosity"]),
        Some(&json!("output")),
        accept,
    )
    .unwrap();
    assert!(!again.changed);
}

#[test]
fn removing_from_a_missing_file_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let edit = edit_key_if(&path, &key(&["a"]), None, accept).unwrap();
    assert!(!edit.changed);
    assert!(!path.exists());
    assert_eq!(
        fs::read_dir(dir.path()).unwrap().count(),
        0,
        "no lock file either"
    );
}

#[test]
fn a_refused_candidate_leaves_the_file_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, "{ \"a\": 1 } // note\n").unwrap();
    let seen = std::cell::RefCell::new(None);
    let error = edit_key_if(&path, &key(&["b"]), Some(&json!(2)), |candidate| {
        *seen.borrow_mut() = Some(candidate.clone());
        Err(ConfigError::global("no", "never"))
    })
    .unwrap_err();
    assert_eq!(error.problem(), "no");
    assert_eq!(seen.into_inner(), Some(json!({"a": 1, "b": 2})));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"a\": 1 } // note\n");
}

#[test]
fn an_unreadable_file_is_reported_rather_than_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, "{ broken").unwrap();
    let error = edit_key_if(&path, &key(&["a"]), Some(&json!(1)), accept).unwrap_err();
    assert!(error.problem().contains("not valid JSONC"), "{error}");
    fs::write(&path, "[]").unwrap();
    let error = read(&path).unwrap_err();
    assert!(error.problem().contains("JSON object"), "{error}");
    let directory = dir.path().join("dir");
    fs::create_dir(&directory).unwrap();
    assert!(
        read(&directory)
            .unwrap_err()
            .problem()
            .contains("could not be read")
    );
}

#[cfg(unix)]
#[test]
fn a_linked_config_is_written_at_its_target() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.json");
    fs::write(&real, "{}").unwrap();
    let link = dir.path().join("config.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    edit_key_if(&link, &key(&["a"]), Some(&json!(1)), accept).unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(read(&real).unwrap().1, json!({"a": 1}));
}

#[test]
fn a_replacement_is_written_when_the_file_is_still_what_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let draft = dir.path().join("draft.json");
    fs::write(&path, "{}\n").unwrap();
    let edit = replace_if(
        &path,
        Some("{}\n"),
        "{ \"a\": 1 } // mine\n",
        &draft,
        accept,
    )
    .unwrap();
    assert!(edit.changed);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"a\": 1 } // mine\n");
    let same = replace_if(
        &path,
        Some("{ \"a\": 1 } // mine\n"),
        "{ \"a\": 1 } // mine\n",
        &draft,
        accept,
    )
    .unwrap();
    assert!(!same.changed);
}

#[test]
fn a_replacement_creates_a_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let edit = replace_if(&path, None, "{\"a\": 1}\n", &path, accept).unwrap();
    assert!(edit.changed);
    assert_eq!(read(&path).unwrap().1, json!({"a": 1}));
}

#[test]
fn a_replacement_is_refused_when_the_file_moved_on_or_the_draft_is_broken() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let draft = dir.path().join("draft.json");
    fs::write(&path, "{\"b\": 2}").unwrap();
    let moved = replace_if(&path, Some("{}"), "{\"a\": 1}", &draft, accept).unwrap_err();
    assert!(
        moved
            .problem()
            .contains("changed while it was being edited"),
        "{moved}"
    );
    let broken = replace_if(&path, Some("{\"b\": 2}"), "{ nope", &draft, accept).unwrap_err();
    assert_eq!(broken.source(), Some(draft.display().to_string().as_str()));
    let refused = replace_if(&path, Some("{\"b\": 2}"), "{}", &draft, |_| {
        Err(ConfigError::global("no", "never"))
    })
    .unwrap_err();
    assert_eq!(refused.problem(), "no");
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"b\": 2}");
}

#[test]
fn duplicate_properties_edit_and_remove_the_effective_last_property() {
    let before = r#"{"model":{"default":"first","default":"second"},"model":{"default":"older"}}"#;
    let updated = set(before, &["model", "default"], json!("new"));
    assert_eq!(
        files::parse_jsonc(&updated).unwrap(),
        Some(json!({"model": {"default": "new"}}))
    );

    let removed = unset(r#"{"a":1,"a":2}"#, &["a"]);
    assert_eq!(files::parse_jsonc(&removed).unwrap(), Some(json!({})));

    let nested = unset(r#"{"a":{"b":1},"a":{"b":2}}"#, &["a", "b"]);
    assert_eq!(files::parse_jsonc(&nested).unwrap(), Some(json!({"a": {}})));
}

/// The CST keeps a number as text, so it takes one the config parser cannot
/// hold. The nightly fuzz run found the first case.
#[test]
fn an_edit_refuses_a_number_the_config_parser_cannot_hold() {
    for text in [
        "8918998908988889E89198909",
        r#"{"a": 1e999}"#,
        r#"{"tui": {"bash_verbosity": 1, "other": [-1e999]}}"#,
        "\u{feff}{\"a\": 1e999}",
    ] {
        for value in [None, Some(json!("output"))] {
            let (problem, _) = edit_text(text, &key(&["tui", "bash_verbosity"]), value.as_ref())
                .expect_err("the document cannot be read back");
            assert!(problem.contains("is not valid JSONC"), "{problem}");
            assert!(problem.contains("number out of range"), "{problem}");
        }
    }
}

#[test]
fn an_edit_keeps_the_largest_number_the_config_parser_holds() {
    let text = r#"{"a": 1.7976931348623157e308, "b": 1}"#;
    let removed = unset(text, &["b"]);
    assert!(removed.contains("1.7976931348623157e308"), "{removed}");
    assert_eq!(
        files::parse_jsonc(&removed).unwrap(),
        Some(json!({"a": f64::MAX}))
    );
}

use proptest::prelude::*;

fn json_value() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|number| json!(number)),
        "[a-zA-Z0-9 \"\\\\\\n\\t<>&é😀]{0,24}".prop_map(Value::String),
        prop::collection::vec(any::<i64>(), 0..4).prop_map(|items| json!(items)),
        prop::collection::vec(("[a-z_]{0,8}", any::<i64>()), 0..3).prop_map(|pairs| Value::Object(
            pairs
                .into_iter()
                .map(|(key, value)| (key, Value::from(value)))
                .collect()
        )),
    ]
}

fn at_path<'a>(mut value: &'a Value, path: &[String]) -> Option<&'a Value> {
    for segment in path {
        value = value.as_object()?.get(segment)?;
    }
    Some(value)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Setting a value into arbitrary JSONC text either refuses a document that
    /// is not an object or produces parseable JSONC holding that value, with a
    /// leading BOM kept.
    #[test]
    fn setting_a_value_round_trips_through_the_parser(
        bytes in prop::collection::vec(any::<u8>(), 0..160),
        value in json_value(),
    ) {
        let text = String::from_utf8_lossy(&bytes);
        let key = key(&["tui", "bash_verbosity"]);
        match edit_text(&text, &key, Some(&value)) {
            Ok(updated) => {
                if text.starts_with('\u{feff}') {
                    let bom = '\u{feff}';
                    prop_assert!(updated.starts_with(bom));
                }
                let parsed = files::parse_jsonc(&updated)
                    .expect("an edit produces valid JSONC")
                    .expect("an edit produces a document");
                prop_assert_eq!(at_path(&parsed, &key), Some(&value));
            }
            Err((problem, _)) => {
                prop_assert!(problem.contains("not valid JSONC")
                    || problem.contains("top level")
                    || problem.contains("other than an object"));
            }
        }
    }

    /// A set followed by an unset on a removed path restores the original
    /// document's settings, whatever shape the value had.
    #[test]
    fn setting_then_unsetting_restores_the_original_settings(
        segment in "[a-zA-Z0-9_-]{1,12}",
        value in json_value(),
    ) {
        let base = "{\n  // keep me\n  \"model\": {\"default\": \"a/b\",},\n  \"tui\": {\"theme\": \"dark\",},\n}\n";
        let path = key(&["property_fuzz", &segment, "leaf"]);
        let updated = edit_text(base, &path, Some(&value)).expect("valid base edits");
        prop_assert!(updated.contains("// keep me"));
        let parsed = files::parse_jsonc(&updated).unwrap().unwrap();
        prop_assert_eq!(at_path(&parsed, &path), Some(&value));
        let restored = edit_text(&updated, &path, None).expect("written key can be removed");
        prop_assert!(restored.contains("// keep me"));
        let restored_value = files::parse_jsonc(&restored).unwrap().unwrap();
        prop_assert!(at_path(&restored_value, &path).is_none());
        prop_assert_eq!(
            at_path(&restored_value, &key(&["model", "default"])),
            Some(&json!("a/b"))
        );
        prop_assert_eq!(
            at_path(&restored_value, &key(&["tui", "theme"])),
            Some(&json!("dark"))
        );
    }

    /// Unsetting arbitrary text never panics; when the input is an object, the
    /// result still parses and no longer offers that key through its object.
    #[test]
    fn unsetting_arbitrary_text_keeps_valid_jsonc(bytes in prop::collection::vec(any::<u8>(), 0..160)) {
        let text = String::from_utf8_lossy(&bytes);
        let path = key(&["tui", "bash_verbosity"]);
        if let Ok(updated) = edit_text(&text, &path, None) {
            if text.starts_with('\u{feff}') {
                let bom = '\u{feff}';
                prop_assert!(updated.starts_with(bom));
            }
            if let Ok(Some(Value::Object(before))) = files::parse_jsonc(&text) {
                let after = files::parse_jsonc(&updated)
                    .expect("unset keeps valid JSONC")
                    .expect("unset keeps a document");
                let tui_was_object = before.get("tui").is_some_and(Value::is_object);
                if tui_was_object {
                    prop_assert!(at_path(&after, &path).is_none());
                }
            }
        }
    }
}

#[test]
fn a_created_file_names_its_schema_first_and_an_existing_one_gains_none() {
    let dir = tempfile::tempdir().expect("temp dir");
    let created = dir.path().join("created.json");
    let existing = dir.path().join("existing.json");
    fs::write(&existing, "{}\n").expect("write");

    for path in [&created, &existing] {
        edit_key_if::<ConfigError>(path, &key(&["theme"]), Some(&json!("light")), |_| Ok(()))
            .expect("the edit is made");
    }

    let start = NEW_CONFIG_FILE.trim_end_matches("\n}\n");
    let text = fs::read_to_string(&created).expect("created");
    assert!(text.starts_with(start), "{text}");
    assert_eq!(read(&existing).unwrap().1, json!({"theme": "light"}));
}

#[test]
fn the_new_file_is_config_that_names_the_published_schema() {
    let settings = files::parse_settings(Path::new("new"), NEW_CONFIG_FILE).expect("JSONC");
    assert_eq!(settings, json!({ "$schema": SCHEMA_URL }));
}

#[test]
fn an_edit_that_changes_nothing_leaves_the_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, "{\"a\": 1}\n").unwrap();
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let edits = [(key(&["a"]), Some(json!(1))), (key(&["b"]), None)];
    let edit = edit_keys_if(&path, &edits, |_, _| Ok::<_, ConfigError>(())).unwrap();
    assert!(!edit.changed);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
}

#[test]
fn a_changed_list_keeps_what_is_written_beside_the_change() {
    let text = r#"{
  "hooks": {
    "handlers": [
      // Why this one.
      { "type": "command", "event": "turn_end", "command": "/a" },
      // { "event": "turn_end", "type": "command", "command": "/parked" },
      { "event": "turn_end", "type": "command", "command": "/b" }, // And this.
      { "event": "turn_end", "type": "command", "command": "/c" }
    ]
  }
}
"#;
    let key = ["hooks".to_owned(), "handlers".to_owned()];
    let hook = |at: &str| json!({"event": "turn_end", "type": "command", "command": at});
    let set = |hooks: &[&str]| {
        let hooks: Vec<Value> = hooks.iter().map(|at| hook(at)).collect();
        let text = edit_text(text, &key, Some(&json!(hooks))).expect("changed");
        let read = files::parse_jsonc(&text).expect("parsed").expect("held");
        assert_eq!(read["hooks"]["handlers"], json!(hooks), "{text}");
        text
    };
    let whole = [
        ["/a", "/b", "/x"].as_slice(),
        &["/a", "/b", "/c", "/d"],
        &["/a", "/b"],
        &["/a", "/x", "/c"],
        &["/a", "/c"],
        &["/a", "/b", "/new", "/c"],
    ];
    for hooks in whole {
        let text = set(hooks);
        assert!(text.contains("// Why this one."), "{text}");
        assert!(text.contains("/parked"), "{text}");
        assert!(
            text.contains(r#"{ "type": "command", "event": "turn_end", "command": "/a" }"#),
            "{text}"
        );
    }
    assert!(set(&["/a", "/b", "/c"]) == text);
    set(&["/c"]);
    set(&["/x"]);
    let words = r#"{"hosts": ["a", "b", "c"]}"#;
    let hosts = ["hosts".to_owned()];
    let changed = edit_text(words, &hosts, Some(&json!(["a", "x", "c"]))).expect("changed");
    let read = files::parse_jsonc(&changed).expect("parsed").expect("held");
    assert_eq!(read, json!({"hosts": ["a", "x", "c"]}), "{changed}");
}
