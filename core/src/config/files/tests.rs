use super::*;
use serde_json::json;
use std::fs;

fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// A temporary directory holding `files`, with every parent created.
fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        fs::write(&path, contents).expect("write");
    }
    dir
}

#[test]
fn servo_config_replaces_the_whole_path() {
    assert_eq!(
        user_config_path(&env(&[
            ("SERVO_CONFIG", "/etc/servo.json"),
            ("SERVO_HOME", "/opt/servo"),
            ("HOME", "/home/u"),
        ])),
        Some(PathBuf::from("/etc/servo.json"))
    );
}

#[test]
fn servo_home_replaces_the_default_directory() {
    assert_eq!(
        user_config_path(&env(&[("SERVO_HOME", "/opt/servo"), ("HOME", "/home/u")])),
        Some(PathBuf::from("/opt/servo/config.json"))
    );
    assert_eq!(
        user_config_path(&env(&[("HOME", "/home/u")])),
        Some(PathBuf::from("/home/u/.servo/config.json"))
    );
    assert_eq!(
        user_themes_dir(&env(&[("SERVO_HOME", "/opt/servo"), ("HOME", "/home/u")])),
        Some(PathBuf::from("/opt/servo/themes"))
    );
}

#[test]
fn an_empty_variable_counts_as_unset() {
    assert_eq!(
        user_config_path(&env(&[("SERVO_CONFIG", ""), ("HOME", "/home/u")])),
        Some(PathBuf::from("/home/u/.servo/config.json"))
    );
    assert_eq!(user_config_path(&env(&[("SERVO_CONFIG", "")])), None);
}

#[test]
fn project_files_are_ordered_root_down_to_cwd() {
    let dir = tree(&[
        (".git/HEAD", ""),
        (".servo.json", "{}"),
        ("sub/.servo.json", "{}"),
        ("sub/deeper/.servo.json", "{}"),
    ]);
    let cwd = dir.path().join("sub/deeper");
    assert_eq!(
        project_files(&cwd),
        vec![
            dir.path().join(".servo.json"),
            dir.path().join("sub/.servo.json"),
            cwd.join(".servo.json"),
        ]
    );
}

#[test]
fn a_directory_without_a_file_is_skipped() {
    let dir = tree(&[(".git/HEAD", ""), ("sub/.servo.json", "{}")]);
    assert_eq!(
        project_files(&dir.path().join("sub")),
        vec![dir.path().join("sub/.servo.json")]
    );
}

#[test]
fn a_worktree_git_file_still_marks_the_root() {
    let dir = tree(&[
        (".git", "gitdir: /elsewhere/.git/worktrees/x\n"),
        (".servo.json", "{}"),
        ("crate/.servo.json", "{}"),
    ]);
    assert_eq!(
        project_files(&dir.path().join("crate")),
        vec![
            dir.path().join(".servo.json"),
            dir.path().join("crate/.servo.json"),
        ]
    );
}

#[test]
fn outside_a_repository_only_the_cwd_is_checked() {
    let dir = tree(&[(".servo.json", "{}"), ("sub/.servo.json", "{}")]);
    let cwd = dir.path().join("sub");
    let found = project_files(&cwd);
    assert_eq!(found, vec![cwd.join(".servo.json")]);
}

#[test]
fn a_missing_layer_is_not_an_error() {
    let dir = tree(&[]);
    assert_eq!(
        read_layer(&dir.path().join("config.json"), false).expect("absent is fine"),
        None
    );
}

#[test]
fn a_syntax_error_names_the_file_and_the_position() {
    let dir = tree(&[("config.json", "{ \"model\": }")]);
    let error = read_layer(&dir.path().join("config.json"), false).expect_err("bad json");
    assert!(
        error.problem().starts_with("is not valid JSONC"),
        "{}",
        error.problem()
    );
    assert!(error.problem().contains("line"), "{}", error.problem());
    assert_eq!(
        error.source(),
        Some(dir.path().join("config.json").to_string_lossy().as_ref())
    );
}

#[test]
fn comments_and_trailing_commas_parse_as_jsonc() {
    let dir = tree(&[(
        "config.json",
        "\u{feff}{\n// a line comment\n\"model\": {\"default\": \"openai/gpt-5\"}, /* block */\n}\n",
    )]);
    let (value, origins) = read_layer(&dir.path().join("config.json"), false)
        .expect("jsonc")
        .expect("a layer");
    assert_eq!(value, json!({ "model": { "default": "openai/gpt-5" } }));
    assert_eq!(
        origins.get(&vec!["model".into(), "default".into()]),
        Some(&dir.path().join("config.json"))
    );
}

#[test]
fn a_comments_only_layer_is_empty_settings() {
    let dir = tree(&[("config.json", "// nothing yet\n")]);
    let (value, _) = read_layer(&dir.path().join("config.json"), false)
        .expect("comment only")
        .expect("a layer");
    assert_eq!(value, json!({}));
}

#[test]
fn loose_json5_extensions_are_refused() {
    for text in [
        "{model: 'x'}",
        "{\"a\": 0x10}",
        "{\"a\": .5}",
        "{\"a\": +1}",
    ] {
        assert!(parse_jsonc(text).is_err(), "accepted {text}");
    }
}

#[test]
fn a_non_object_file_is_rejected() {
    let dir = tree(&[("config.json", "[1, 2]")]);
    let error = read_layer(&dir.path().join("config.json"), false).expect_err("an array");
    assert_eq!(error.problem(), "must hold a JSON object at the top level");
}

#[test]
fn objects_merge_key_by_key_and_arrays_replace() {
    let mut base = json!({
        "model": "a",
        "providers": { "one": { "base_url": "u1", "api_key_env": "K1" } },
        "bash": { "env_strip": ["A", "B"] }
    });
    merge(
        &mut base,
        json!({
            "model": "b",
            "providers": { "one": { "api_key_env": "K2" }, "two": {} },
            "bash": { "env_strip": ["C"] }
        }),
    );
    assert_eq!(
        base,
        json!({
            "model": "b",
            "providers": {
                "one": { "base_url": "u1", "api_key_env": "K2" },
                "two": {}
            },
            "bash": { "env_strip": ["C"] }
        })
    );
}

#[test]
fn provenance_keeps_the_first_block_origin_and_the_winning_leaf() {
    let mut base = json!({});
    let mut origins = Origins::new();
    let first = PathBuf::from("user.json");
    let mut layer_origins = Origins::new();
    let value = json!({ "providers": { "openai": { "base_url": "u", "headers": { "a": "1" } } } });
    collect_origins(&value, &mut Vec::new(), &first, &mut layer_origins);
    merge_origins(&mut base, value, &mut origins, &layer_origins);

    let second = PathBuf::from("project.json");
    let mut layer_origins = Origins::new();
    let value = json!({ "providers": { "openai": { "headers": ["replaced"] } } });
    collect_origins(&value, &mut Vec::new(), &second, &mut layer_origins);
    merge_origins(&mut base, value, &mut origins, &layer_origins);

    let provider = vec!["providers".into(), "openai".into()];
    assert_eq!(origins.get(&provider), Some(&first));
    assert_eq!(
        origins.get(&vec![
            "providers".into(),
            "openai".into(),
            "base_url".into()
        ]),
        Some(&first)
    );
    assert_eq!(
        origins.get(&vec!["providers".into(), "openai".into(), "headers".into()]),
        Some(&second)
    );
    assert_eq!(
        origins.get(&vec![
            "providers".into(),
            "openai".into(),
            "headers".into(),
            "a".into()
        ]),
        None
    );
}

#[test]
fn a_file_that_cannot_be_read_says_which_file_it_was() {
    let dir = tree(&[("config.json", "{}")]);
    let path = dir.path().join("config.json");
    fs::remove_file(&path).expect("the file goes away");
    fs::create_dir(&path).expect("a directory takes its place");

    let error = read_layer(&path, false).expect_err("a directory is not a config file");
    assert!(
        error.problem().starts_with("could not be read"),
        "{}",
        error.problem()
    );
    assert_eq!(
        error.source(),
        Some(path.to_string_lossy().as_ref()),
        "the message names the file"
    );
}

fn edited(text: &str, id: &str, disabled: bool) -> String {
    edit_plugin_disabled(text, id, disabled).expect("the edit succeeds")
}

fn parse_text(text: &str) -> Value {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    parse_jsonc(body)
        .expect("the result is JSONC")
        .expect("a value")
}

#[test]
fn disabling_adds_a_plugin_and_preserves_comments_and_trailing_commas() {
    let before = "{\n  // keep this\n  \"model\": { \"default\": \"x\" },\n}\n";
    let after = edited(before, "jobs", true);
    assert!(after.contains("// keep this"), "{after}");
    assert!(after.contains("\"jobs\""), "{after}");
    assert_eq!(
        parse_text(&after),
        json!({
            "model": { "default": "x" },
            "jobs": { "disabled": true }
        })
    );
}

#[test]
fn disabling_adds_to_empty_inline_objects_and_comment_only_files() {
    assert_eq!(
        edited("{}", "jobs", true),
        "{\n  \"jobs\": {\n    \"disabled\": true\n  }\n}\n"
    );
    assert_eq!(
        edited("{\"a\":1}", "jobs", true),
        "{\n  \"a\":1,\n  \"jobs\": {\n    \"disabled\": true\n  }\n}"
    );
    let comment = "// nothing here yet\n";
    let after = edited(comment, "jobs", true);
    assert!(after.starts_with("// nothing here yet\n{\n"), "{after}");
    assert_eq!(parse_text(&after), json!({"jobs": {"disabled": true}}));
    // A file that is only a comment is left alone when nothing is added.
    assert_eq!(edited(comment, "jobs", false), comment);
}

#[test]
fn the_editor_preserves_a_bom_and_keeps_the_file_valid() {
    let before = "\u{feff}{\n  \"model\": {}\n}\n";
    let after = edited(before, "jobs", true);
    assert!(after.starts_with('\u{feff}'), "{after:?}");
    assert_eq!(parse_text(&after)["jobs"]["disabled"], true);
    let removed = edited(&after, "jobs", false);
    assert!(removed.starts_with('\u{feff}'), "{removed:?}");
    assert_eq!(parse_text(&removed), json!({"model": {}, "jobs": {}}));
}

#[test]
fn enabling_changes_false_to_true_or_inserts_into_the_plugin_object() {
    let before = "{\n  \"jobs\": {\n    \"disabled\": false, // temporary\n    \"hook_timeout_s\": 4\n  }\n}\n";
    let after = edited(before, "jobs", true);
    assert!(after.contains("// temporary"), "{after}");
    assert_eq!(parse_text(&after)["jobs"]["disabled"], true);
    assert_eq!(parse_text(&after)["jobs"]["hook_timeout_s"], 4);

    let inserted = edited(
        "{\n  \"jobs\": {\n    \"hook_timeout_s\": 4\n  }\n}\n",
        "jobs",
        true,
    );
    assert_eq!(parse_text(&inserted)["jobs"]["disabled"], true);
    assert_eq!(parse_text(&inserted)["jobs"]["hook_timeout_s"], 4);
    // Already disabled is not rewritten.
    let unchanged = "{\"jobs\":{\"disabled\":true}}";
    assert_eq!(edited(unchanged, "jobs", true), unchanged);
}

#[test]
fn enabling_removes_only_the_disabled_key_and_its_comma() {
    let multiline =
        "{\n  \"jobs\": {\n    \"disabled\": true,\n    \"hook_timeout_s\": 4\n  }\n}\n";
    let after = edited(multiline, "jobs", false);
    assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));
    assert!(after.contains("hook_timeout_s"), "{after}");

    let last = "{\n  \"jobs\": {\n    \"hook_timeout_s\": 4,\n    \"disabled\": true\n  }\n}\n";
    let after = edited(last, "jobs", false);
    assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

    let inline = "{\"jobs\":{\"disabled\": true, \"hook_timeout_s\": 4}}";
    let after = edited(inline, "jobs", false);
    assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

    let commented = "{\n  \"jobs\": {\n    \"disabled\": true, // off for now\n    \"hook_timeout_s\": 4\n  }\n}\n";
    let after = edited(commented, "jobs", false);
    assert!(after.contains("// off for now"), "{after}");
    assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));
}

#[test]
fn enabling_overrides_a_plugin_that_is_disabled_under_experimental() {
    let text = r#"{"experimental": {"jobs": {"disabled": true}}}"#;
    let enabled = parse_jsonc(&edited(text, "jobs", false)).expect("JSONC");
    assert_eq!(
        enabled,
        Some(json!({
            "experimental": { "jobs": { "disabled": true } },
            "jobs": { "disabled": false }
        }))
    );
    assert_eq!(edited(text, "agents", false), text);
}

#[test]
fn enabling_removes_a_disabled_key_whose_comma_is_on_a_later_line() {
    let later =
        "{\n  \"jobs\": {\n    \"disabled\": true\n    ,\n    \"hook_timeout_s\": 4\n  }\n}\n";
    let after = edited(later, "jobs", false);
    assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

    // The comma leads the next property's own line, and CRLF ends each one.
    let leading = "{\r\n  \"jobs\": {\r\n    \"disabled\": true\r\n    , \"hook_timeout_s\": 4\r\n  }\r\n}\r\n";
    let after = edited(leading, "jobs", false);
    assert_eq!(parse_text(&after), json!({"jobs": {"hook_timeout_s": 4}}));

    // A trailing comma on a later line, with nothing after it.
    let trailing = "{\n  \"jobs\": {\n    \"disabled\": true\n\n    ,\n  }\n}\n";
    let after = edited(trailing, "jobs", false);
    assert_eq!(parse_text(&after), json!({"jobs": {}}));
}

#[test]
fn editing_handles_a_closing_brace_with_a_trailing_comment() {
    let before = "{\n  \"a\": 1\n} // end\n";
    let after = edited(before, "jobs", true);
    assert!(after.ends_with("} // end\n"), "{after:?}");
    assert_eq!(
        parse_text(&after),
        json!({"a": 1, "jobs": {"disabled": true}})
    );
}

#[test]
fn the_editor_refuses_broken_shapes_with_a_two_line_error() {
    let (problem, hint) = edit_plugin_disabled("{", "jobs", true).expect_err("bad jsonc");
    assert!(problem.contains("not valid JSONC"), "{problem}");
    assert!(!hint.is_empty());
    let (problem, hint) = edit_plugin_disabled("[]", "jobs", true).expect_err("not object");
    assert!(problem.contains("object at the top level"), "{problem}");
    assert!(hint.contains("{ }"), "{hint}");
    let (problem, hint) =
        edit_plugin_disabled("{\"jobs\": 3}", "jobs", true).expect_err("not object");
    assert!(problem.contains("jobs"), "{problem}");
    assert!(hint.contains("set jobs to an object"), "{hint}");
}

#[test]
fn set_plugin_disabled_creates_private_files_and_preserves_existing_modes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("nested").join("config.json");
    let edit = super::set_plugin_disabled(&path, "jobs", true).expect("creates");
    assert!(edit.changed);
    let text = fs::read_to_string(&path).expect("written");
    assert_eq!(
        parse_text(&text),
        json!({"$schema": "https://getservo.dev/config.json", "jobs": {"disabled": true}})
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let edit = super::set_plugin_disabled(&path, "jobs", true).expect("already disabled");
    assert!(!edit.changed);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    let edit = super::set_plugin_disabled(&path, "jobs", false).expect("enables");
    assert!(edit.changed);
    assert_eq!(
        parse_text(&fs::read_to_string(&path).unwrap()),
        json!({"$schema": "https://getservo.dev/config.json", "jobs": {}})
    );

    let absent = dir.path().join("missing").join("config.json");
    let edit = super::set_plugin_disabled(&absent, "jobs", false).expect("no-op");
    assert!(!edit.changed);
    assert!(
        !absent.exists(),
        "enabling an absent file must not create it"
    );
}

#[cfg(unix)]
#[test]
fn set_plugin_disabled_writes_through_a_symlinked_config() {
    use std::os::unix::fs::symlink;
    let dir = tree(&[("dotfiles/config.json", "{}")]);
    let target = dir.path().join("dotfiles/config.json");
    let path = dir.path().join("config.json");
    symlink(&target, &path).expect("link");

    super::set_plugin_disabled(&path, "jobs", true).expect("writes");

    assert_eq!(fs::read_link(&path).expect("still a link"), target);
    assert_eq!(
        parse_text(&fs::read_to_string(&target).unwrap()),
        json!({"jobs": {"disabled": true}})
    );
}

#[cfg(unix)]
#[test]
fn set_plugin_disabled_keeps_a_chain_of_relative_links_and_a_missing_target() {
    use std::os::unix::fs::symlink;
    let dir = tree(&[("home/.keep", "")]);
    let path = dir.path().join("home/config.json");
    symlink("second.json", &path).expect("link");
    symlink(
        "../dotfiles/config.json",
        dir.path().join("home/second.json"),
    )
    .expect("link");

    super::set_plugin_disabled(&path, "jobs", true).expect("writes");

    assert_eq!(fs::read_link(&path).unwrap(), Path::new("second.json"));
    assert_eq!(
        fs::read_link(dir.path().join("home/second.json")).unwrap(),
        Path::new("../dotfiles/config.json")
    );
    assert_eq!(
        parse_text(&fs::read_to_string(dir.path().join("dotfiles/config.json")).unwrap()),
        json!({"$schema": "https://getservo.dev/config.json", "jobs": {"disabled": true}})
    );
}

#[cfg(unix)]
#[test]
fn set_plugin_disabled_leaves_a_link_alone_when_its_target_cannot_be_written() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let dir = tree(&[("locked/config.json", "{}")]);
    let locked = dir.path().join("locked");
    let path = dir.path().join("config.json");
    symlink("locked/config.json", &path).expect("link");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();

    let result = super::set_plugin_disabled(&path, "jobs", true);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();

    let error = result.expect_err("the target's directory is read-only");
    assert!(
        error.problem().contains("could not be written"),
        "{}",
        error.problem()
    );
    assert!(fs::read_link(&path).is_ok(), "the link survives");
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
}

#[cfg(unix)]
#[test]
fn set_plugin_disabled_waits_for_the_other_writer_and_keeps_its_edit() {
    use nix::fcntl::{Flock, FlockArg};
    let dir = tree(&[("config.json", "{}")]);
    let path = dir.path().join("config.json");
    let lock = fs::File::create(dir.path().join("config.json.lock")).expect("lock file");
    let lock = Flock::lock(lock, FlockArg::LockExclusive).expect("locked");

    let edited = path.clone();
    let edit = std::thread::spawn(move || super::set_plugin_disabled(&edited, "jobs", true));
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!edit.is_finished(), "the edit did not wait for the lock");
    fs::write(&path, r#"{"tui": {"disabled": true}}"#).expect("the other writer");
    drop(lock);

    assert!(edit.join().expect("joins").expect("edits").changed);
    let written = parse_jsonc(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        written,
        Some(json!({"jobs": {"disabled": true}, "tui": {"disabled": true}}))
    );
}

/// A process that never lets go costs one write, which says what to do about it.
#[test]
fn a_config_lock_that_is_never_let_go_of_is_named_after_a_while() {
    use crate::durable::tests::{hold, in_time};
    let dir = tree(&[("config.json", "{}"), ("locks/kept", "")]);
    let path = dir.path().join("config.json");
    let locks = dir.path().join("locks");
    for (lock_dir, lock) in [
        (None, dir.path().join("config.json.lock")),
        (
            Some(locks.clone()),
            locks.join(format!("{}.lock", digest_of(&path))),
        ),
    ] {
        let _held = hold(&lock);
        let target = path.clone();
        let limit = std::time::Duration::from_millis(50);

        let refused = in_time(move || {
            super::lock_config_within(&target, lock_dir.as_deref(), limit).map(drop)
        });

        let error = refused.expect_err("still held");
        assert_eq!(error.source(), path.to_str());
        assert_eq!(
            error.problem(),
            format!(
                "could not be written: its lock {} could not be taken: another process does \
                 not let go of it",
                lock.display()
            )
        );
        assert_eq!(
            error.hint(),
            "end the process that lsof shows for the lock, and try again"
        );
        assert!(
            lock.exists(),
            "a lock is never removed from under its holder"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }
}

#[test]
fn a_config_write_gives_up_on_its_lock_after_ten_seconds() {
    let dir = tree(&[("config.json", "{}")]);
    let path = dir.path().join("config.json");
    let _held = crate::durable::tests::hold(&dir.path().join("config.json.lock"));
    let written = path.clone();
    let refused =
        crate::durable::tests::given_up(move || super::set_plugin_disabled(&written, "jobs", true));
    assert!(refused.problem().contains("lock"), "{}", refused.problem());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
}

#[cfg(unix)]
#[test]
fn set_plugin_disabled_refuses_to_write_when_it_cannot_lock() {
    let dir = tree(&[("config.json", "{}")]);
    let path = dir.path().join("config.json");
    fs::create_dir(dir.path().join("config.json.lock")).expect("a directory in the way");

    let error = super::set_plugin_disabled(&path, "jobs", true).expect_err("no lock");
    assert!(error.problem().contains("lock"), "{}", error.problem());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
}

#[test]
fn set_plugin_disabled_leaves_no_lock_behind_when_nothing_changes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("home/config.json");
    let edit = super::set_plugin_disabled(&path, "jobs", false).expect("a no-op");
    assert!(!edit.changed);
    assert!(!dir.path().join("home").exists(), "nothing is created");
}

#[test]
fn set_plugin_disabled_reports_a_file_write_failure() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    fs::create_dir(&path).expect("a directory takes the file's place");
    let error = super::set_plugin_disabled(&path, "jobs", true).expect_err("unreadable");
    assert!(
        error.problem().contains("could not be read"),
        "{}",
        error.problem()
    );
    assert_eq!(error.source(), Some(path.to_string_lossy().as_ref()));
}

fn path(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|key| (*key).to_owned()).collect()
}

fn set(text: &str, keys: &[&str], value: Value) -> String {
    edit_keys(text, &path(keys), &Change::Set(value)).expect("the edit succeeds")
}

fn removed(text: &str, keys: &[&str]) -> String {
    edit_keys(text, &path(keys), &Change::Remove).expect("the edit succeeds")
}

#[test]
fn setting_into_an_empty_file_writes_a_document_laid_out_for_reading() {
    assert_eq!(
        set("", &["hello", "mode"], json!("fast")),
        "{\n  \"hello\": {\n    \"mode\": \"fast\"\n  }\n}\n"
    );
}

#[test]
fn setting_into_a_comment_only_file_keeps_the_comment_above_the_document() {
    let after = set("// nothing yet\n", &["hello", "mode"], json!(1));
    assert_eq!(
        after,
        "// nothing yet\n{\n  \"hello\": {\n    \"mode\": 1\n  }\n}\n"
    );
    let unterminated = set("// nothing yet", &["hello", "mode"], json!(1));
    assert!(
        unterminated.starts_with("// nothing yet\n{\n"),
        "{unterminated:?}"
    );
    assert_eq!(parse_text(&unterminated), json!({"hello": {"mode": 1}}));
    let block = set("/* header */", &["hello"], json!(true));
    assert!(block.starts_with("/* header */\n{"), "{block:?}");
}

#[test]
fn setting_into_an_empty_object_replaces_it_with_a_pretty_document() {
    let pretty_doc = "{\n  \"hello\": {\n    \"mode\": \"fast\"\n  }\n}\n";
    assert_eq!(set("{}", &["hello", "mode"], json!("fast")), pretty_doc);
    assert_eq!(set("{}\n", &["hello", "mode"], json!("fast")), pretty_doc);
    assert_eq!(
        set("  {}  \n\n", &["hello", "mode"], json!("fast")),
        pretty_doc
    );
}

#[test]
fn setting_into_an_object_with_inner_space_or_a_bare_newline_stays_valid() {
    let spaced = set("{ }", &["hello", "mode"], json!(1));
    assert_eq!(parse_text(&spaced), json!({"hello": {"mode": 1}}));
    let broken = set("{\n}\n", &["hello", "mode"], json!(1));
    assert_eq!(parse_text(&broken), json!({"hello": {"mode": 1}}));
    assert!(broken.ends_with("}\n"), "{broken:?}");
}

#[test]
fn setting_into_a_multiline_object_adds_the_missing_comma_and_indents_the_entry() {
    let before = "{\n  \"model\": { \"default\": \"x\" }\n}\n";
    let after = set(before, &["hello", "mode"], json!("fast"));
    assert_eq!(
        after,
        "{\n  \"model\": { \"default\": \"x\" },\n  \"hello\": {\n    \"mode\": \"fast\"\n  }\n}\n"
    );
}

#[test]
fn setting_into_an_object_that_ends_in_a_comma_adds_no_second_one() {
    let before = "{\n  \"model\": 1,\n}\n";
    let after = set(before, &["hello", "mode"], json!(2));
    assert!(!after.contains(",,"), "{after}");
    assert!(!after.contains(", ,"), "{after}");
    assert_eq!(
        parse_text(&after),
        json!({"model": 1, "hello": {"mode": 2}})
    );
}

#[test]
fn setting_into_a_one_line_object_lays_it_out_one_property_per_line() {
    let after = set("{\"a\":1}", &["hello", "mode"], json!(2));
    assert_eq!(
        after,
        "{\n  \"a\":1,\n  \"hello\": {\n    \"mode\": 2\n  }\n}"
    );
    let trailing = set("{\"a\":1,}", &["hello"], json!(2));
    assert_eq!(trailing, "{\n  \"a\":1,\n  \"hello\": 2,\n}");
}

/// A new entry takes the file's own indent, line ending, and trailing comma, and
/// a block emptied of its last key stays.
#[test]
fn an_edit_follows_the_layout_the_file_already_has() {
    for (before, after) in [
        (
            "{\n    \"a\": 1\n}\n",
            "{\n    \"a\": 1,\n    \"jobs\": {\n        \"disabled\": true\n    }\n}\n",
        ),
        (
            "{\n\t\"a\": 1\n}\n",
            "{\n\t\"a\": 1,\n\t\"jobs\": {\n\t\t\"disabled\": true\n\t}\n}\n",
        ),
        (
            "{\r\n  \"a\": 1\r\n}\r\n",
            "{\r\n  \"a\": 1,\r\n  \"jobs\": {\r\n    \"disabled\": true\r\n  }\r\n}\r\n",
        ),
        (
            "{\n  \"a\": 1,\n}\n",
            "{\n  \"a\": 1,\n  \"jobs\": {\n    \"disabled\": true,\n  },\n}\n",
        ),
    ] {
        assert_eq!(edited(before, "jobs", true), after, "{before:?}");
    }
    assert_eq!(
        edited(
            "{\n  \"jobs\": {\n    \"disabled\": true\n  }\n}\n",
            "jobs",
            false
        ),
        "{\n  \"jobs\": {}\n}\n"
    );
    assert_eq!(
        removed("{\"a\": 1, \"a\": 2, \"b\": 3}", &["a"]),
        "{ \"b\": 3}"
    );
}

#[test]
fn missing_objects_along_the_path_are_created() {
    let before = "{\n  \"hello\": {}\n}\n";
    let after = set(before, &["servers", "github", "url"], json!("u"));
    // `hello` is the plugin's block here, so the path is below it.
    assert_eq!(
        parse_text(&after),
        json!({"hello": {}, "servers": {"github": {"url": "u"}}})
    );

    let nested = set(before, &["hello", "servers", "github", "url"], json!("u"));
    assert_eq!(
        parse_text(&nested),
        json!({"hello": {"servers": {"github": {"url": "u"}}}})
    );
    let deeper = set(&nested, &["hello", "servers", "linear", "url"], json!("l"));
    assert_eq!(
        parse_text(&deeper),
        json!({"hello": {"servers": {"github": {"url": "u"}, "linear": {"url": "l"}}}})
    );
}

#[test]
fn an_entry_added_inside_a_multiline_block_lines_up_with_its_siblings() {
    let before = "{\n  \"hello\": {\n    \"mode\": 1\n  }\n}\n";
    assert_eq!(
        set(before, &["hello", "extra"], json!(2)),
        "{\n  \"hello\": {\n    \"mode\": 1,\n    \"extra\": 2\n  }\n}\n"
    );
}

#[test]
fn an_entry_added_after_a_trailing_comment_keeps_the_comment() {
    let before = "{\n  \"a\": 1 // keep me\n}\n";
    let after = set(before, &["hello"], json!(2));
    assert!(after.contains("// keep me"), "{after}");
    assert_eq!(parse_text(&after), json!({"a": 1, "hello": 2}));
}

#[test]
fn replacing_a_leaf_touches_only_the_bytes_of_its_value() {
    let before = "{\n  // the plugin\n  \"hello\": {\n    \"mode\": \"slow\", // how\n    \"other\": 1\n  }\n}\n";
    let after = set(before, &["hello", "mode"], json!("fast"));
    assert_eq!(after, before.replace("\"slow\"", "\"fast\""));
}

#[test]
fn replacing_a_leaf_with_a_multiline_value_continues_at_the_properties_indent() {
    let before = "{\n  \"hello\": {\n    \"servers\": { \"a\": 1 }\n  }\n}\n";
    let after = set(before, &["hello", "servers"], json!({"a": 1, "b": [1, 2]}));
    assert_eq!(
        after,
        "{\n  \"hello\": {\n    \"servers\": {\n      \"a\": 1,\n      \"b\": [1, 2]\n    }\n  }\n}\n"
    );
    // Tabs are the file's own indent, so they lead every continuation line.
    let tabbed = "{\n\t\"hello\": {\n\t\t\"servers\": 0\n\t}\n}\n";
    let after = set(tabbed, &["hello", "servers"], json!({"a": 1}));
    assert_eq!(parse_text(&after), json!({"hello": {"servers": {"a": 1}}}));
    // The two lines of the new value after its opening brace.
    let continuation: Vec<&str> = after
        .lines()
        .skip_while(|line| !line.contains("\"servers\""))
        .skip(1)
        .take(2)
        .collect();
    assert_eq!(continuation.len(), 2, "{after:?}");
    assert!(
        continuation.iter().all(|line| line.starts_with("\t\t")),
        "{after:?}"
    );
}

#[test]
fn replacing_an_object_value_replaces_it_whole_instead_of_merging() {
    let before = "{\"hello\": {\"servers\": {\"a\": 1, \"b\": 2}}}";
    let after = set(before, &["hello", "servers"], json!({"c": 3}));
    assert_eq!(parse_text(&after), json!({"hello": {"servers": {"c": 3}}}));
    let scalar = set(before, &["hello", "servers"], json!("gone"));
    assert_eq!(parse_text(&scalar), json!({"hello": {"servers": "gone"}}));
    let object = set(
        "{\"hello\": {\"mode\": 1}}",
        &["hello", "mode"],
        json!({"x": null}),
    );
    assert_eq!(parse_text(&object), json!({"hello": {"mode": {"x": null}}}));
}

#[test]
fn a_null_is_a_value_to_store_not_a_removal() {
    let after = set(
        "{\"hello\": {\"mode\": 1}}",
        &["hello", "mode"],
        Value::Null,
    );
    assert_eq!(parse_text(&after), json!({"hello": {"mode": null}}));
    let created = set("", &["hello", "mode"], Value::Null);
    assert_eq!(parse_text(&created), json!({"hello": {"mode": null}}));
}

#[test]
fn removing_the_first_middle_and_last_property_keeps_the_rest_valid() {
    let before = "{\n  \"hello\": {\n    \"a\": 1,\n    \"b\": 2,\n    \"c\": 3\n  }\n}\n";
    let first = removed(before, &["hello", "a"]);
    assert_eq!(
        first,
        "{\n  \"hello\": {\n    \"b\": 2,\n    \"c\": 3\n  }\n}\n"
    );
    let middle = removed(before, &["hello", "b"]);
    assert_eq!(
        middle,
        "{\n  \"hello\": {\n    \"a\": 1,\n    \"c\": 3\n  }\n}\n"
    );
    let last = removed(before, &["hello", "c"]);
    assert_eq!(
        last,
        "{\n  \"hello\": {\n    \"a\": 1,\n    \"b\": 2\n  }\n}\n"
    );
}

#[test]
fn removing_the_only_property_leaves_an_empty_block() {
    let before = "{\n  \"hello\": {\n    \"a\": 1\n  }\n}\n";
    let after = removed(before, &["hello", "a"]);
    assert_eq!(parse_text(&after), json!({"hello": {}}));
    let inline = removed("{\"hello\": {\"a\": 1}}", &["hello", "a"]);
    assert_eq!(parse_text(&inline), json!({"hello": {}}));
}

#[test]
fn removing_a_whole_nested_object_takes_everything_under_it() {
    let before = "{\n  \"hello\": {\n    \"servers\": {\n      \"a\": 1,\n      \"b\": [2,\n 3]\n    },\n    \"mode\": 1\n  }\n}\n";
    let after = removed(before, &["hello", "servers"]);
    assert_eq!(parse_text(&after), json!({"hello": {"mode": 1}}));
    assert!(!after.contains("servers"), "{after}");
}

#[test]
fn removing_keeps_the_comments_around_the_property() {
    let before = "{\n  // keep one\n  \"a\": 1, // keep two\n  \"b\": 2, // goes with b\n  \"c\": 3 // keep three\n}\n";
    let after = removed(before, &["b"]);
    assert!(after.contains("// keep one"), "{after}");
    assert!(after.contains("// keep two"), "{after}");
    assert!(after.contains("// keep three"), "{after}");
    assert_eq!(parse_text(&after), json!({"a": 1, "c": 3}));
}

/// A comment on the line of a removed key is moved to a line of its own, so the
/// words a person wrote survive the key they sat beside.
#[test]
fn a_comment_trailing_a_removed_key_is_kept_on_its_own_line() {
    for (before, after) in [
        (
            "{\n  \"a\": 1, // one\n  \"b\": 2\n}\n",
            "{\n  // one\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"b\": 2,\n  \"a\": 1 // last\n}\n",
            "{\n  \"b\": 2\n  // last\n}\n",
        ),
        (
            "{\n\t\"a\": 1, /* block */\n\t\"b\": 2\n}\n",
            "{\n\t/* block */\n\t\"b\": 2\n}\n",
        ),
        (
            "{\r\n  \"a\": 1, // crlf\r\n  \"b\": 2\r\n}\r\n",
            "{\r\n  // crlf\r\n  \"b\": 2\r\n}\r\n",
        ),
        // Before the comma, and two on one line.
        (
            "{\n  \"a\": 1 /* why */,\n  \"b\": 2\n}\n",
            "{\n  /* why */\n  \"b\": 2\n}\n",
        ),
        (
            "{\n  \"a\": 1, /* x */ // y\n  \"b\": 2\n}\n",
            "{\n  /* x */ // y\n  \"b\": 2\n}\n",
        ),
    ] {
        assert_eq!(removed(before, &["a"]), after, "{before:?}");
    }
}

/// Removing what is not there is the same file back, byte for byte, whether
/// the leaf or an object above it is the absent one.
#[test]
fn removing_an_absent_key_changes_nothing() {
    let before = "{\n  // a comment\n  \"hello\": {\n    \"a\": 1\n  },\n}\n";
    assert_eq!(removed(before, &["hello", "zzz"]), before);
    assert_eq!(removed(before, &["hello", "servers", "github"]), before);
    assert_eq!(removed(before, &["other", "a"]), before);
    assert_eq!(removed("", &["hello", "a"]), "");
    assert_eq!(
        removed("// only a comment\n", &["hello", "a"]),
        "// only a comment\n"
    );
    assert_eq!(removed("{}", &["hello", "a"]), "{}");
}

#[test]
fn a_non_object_in_the_middle_of_the_path_is_refused_by_name() {
    let before = "{\"hello\": {\"servers\": 3}}";
    for change in [Change::Set(json!(1)), Change::Remove] {
        let (problem, hint) = edit_keys(before, &path(&["hello", "servers", "github"]), &change)
            .expect_err("servers is a number");
        assert_eq!(problem, "servers is not an object");
        assert_eq!(
            hint,
            "make servers an object before changing what is inside it"
        );
    }
    let (problem, _) = edit_keys(
        "{\"hello\": 3}",
        &path(&["hello", "mode"]),
        &Change::Set(json!(1)),
    )
    .expect_err("the plugin block is a number");
    assert_eq!(problem, "hello is not an object");
    let (problem, _) = edit_keys(
        "{\"hello\": [1]}",
        &path(&["hello", "mode"]),
        &Change::Remove,
    )
    .expect_err("the plugin block is an array");
    assert_eq!(problem, "hello is not an object");
}

/// The last key may be anything, because it is replaced rather than entered.
#[test]
fn a_non_object_at_the_end_of_the_path_is_replaced() {
    let after = set(
        "{\"hello\": {\"servers\": 3}}",
        &["hello", "servers"],
        json!({"a": 1}),
    );
    assert_eq!(parse_text(&after), json!({"hello": {"servers": {"a": 1}}}));
    let gone = removed("{\"hello\": {\"servers\": 3}}", &["hello", "servers"]);
    assert_eq!(parse_text(&gone), json!({"hello": {}}));
}

#[test]
fn text_that_is_not_jsonc_is_refused_in_both_directions() {
    for change in [Change::Set(json!(1)), Change::Remove] {
        let (problem, hint) =
            edit_keys("{\"hello\": ", &path(&["hello", "a"]), &change).expect_err("broken");
        assert!(problem.starts_with("is not valid JSONC"), "{problem}");
        assert_eq!(hint, "fix the syntax in the config file");
    }
    let (problem, _) = edit_keys(
        "{'hello': 1}",
        &path(&["hello", "a"]),
        &Change::Set(json!(1)),
    )
    .expect_err("single quotes are JSON5, not JSONC");
    assert!(problem.starts_with("is not valid JSONC"), "{problem}");
}

#[test]
fn a_top_level_that_is_not_an_object_is_refused_in_both_directions() {
    for text in ["[]", "3", "\"text\"", "null"] {
        for change in [Change::Set(json!(1)), Change::Remove] {
            let (problem, hint) = edit_keys(text, &path(&["hello", "a"]), &change)
                .expect_err("only an object can hold plugin blocks");
            assert_eq!(
                problem, "must hold a JSON object at the top level",
                "{text}"
            );
            assert_eq!(hint, "wrap the settings in { }");
        }
    }
}

#[test]
fn a_byte_order_mark_survives_every_kind_of_edit() {
    let bom = '\u{feff}';
    for before in [
        format!("{bom}{{\n  \"hello\": {{ \"mode\": 1 }}\n}}\n"),
        format!("{bom}{{}}"),
        format!("{bom}"),
        format!("{bom}// c\n"),
    ] {
        let after = set(&before, &["hello", "mode"], json!(2));
        assert!(after.starts_with(bom), "{after:?}");
        assert!(
            !after[bom.len_utf8()..].contains(bom),
            "only one mark: {after:?}"
        );
        assert_eq!(parse_text(&after)["hello"]["mode"], 2);
    }
    let before = format!("{bom}{{\"hello\": {{\"mode\": 1}}}}");
    let after = removed(&before, &["hello", "mode"]);
    assert!(after.starts_with(bom), "{after:?}");
    assert_eq!(parse_text(&after), json!({"hello": {}}));
}

#[test]
fn comments_away_from_the_edit_survive_byte_for_byte() {
    let before = "\
// top comment
{
  /* block
     comment */
  \"model\": { \"default\": \"x\" }, // trailing one
  // before hello
  \"hello\": {
    // inside hello
    \"mode\": \"slow\" // trailing two
  },
  \"tail\": [1, 2, 3] // trailing three
}
// end comment
";
    let after = set(before, &["hello", "mode"], json!("fast"));
    assert_eq!(after, before.replace("\"slow\"", "\"fast\""));

    let added = set(before, &["hello", "extra"], json!(1));
    for comment in [
        "// top comment",
        "/* block\n     comment */",
        "// trailing one",
        "// before hello",
        "// inside hello",
        "// trailing two",
        "// trailing three",
        "// end comment",
    ] {
        assert!(added.contains(comment), "lost {comment:?} in\n{added}");
    }
    assert_eq!(
        parse_text(&added)["hello"],
        json!({"mode": "slow", "extra": 1})
    );
}

#[test]
fn setting_what_is_already_there_changes_no_bytes() {
    let before = "{\n  // c\n  \"hello\": {\n    \"mode\": \"fast\"\n  }\n}\n";
    assert_eq!(set(before, &["hello", "mode"], json!("fast")), before);
    // A value that is laid out differently now is the one thing that may move.
    let created = set("", &["hello", "mode"], json!({"a": [1, 2]}));
    assert_eq!(
        set(&created, &["hello", "mode"], json!({"a": [1, 2]})),
        created,
        "setting the same value on a document this edit wrote is a no-op"
    );
}

#[test]
fn a_name_that_needs_escaping_is_written_escaped_and_found_again() {
    let quote = "a\"b";
    let backslash = "c\\d";
    let created = set("", &[quote, backslash], json!(1));
    assert_eq!(parse_text(&created), json!({quote: {backslash: 1}}));

    let into_object = set("{\"x\": 1}", &[quote, backslash], json!(1));
    assert_eq!(
        parse_text(&into_object),
        json!({"x": 1, quote: {backslash: 1}})
    );

    // The second set finds the entry it wrote instead of adding a twin.
    let replaced = set(&into_object, &[quote, backslash], json!(2));
    assert_eq!(
        parse_text(&replaced),
        json!({"x": 1, quote: {backslash: 2}})
    );
    assert_eq!(replaced.matches("a\\\"b").count(), 1, "{replaced}");

    let gone = removed(&replaced, &[quote, backslash]);
    assert_eq!(parse_text(&gone), json!({"x": 1, quote: {}}));
}

#[test]
fn a_value_with_a_quote_or_a_newline_is_written_as_valid_json() {
    let value = json!({"say": "he said \"hi\"\nthen left", "path": "C:\\dir"});
    for before in ["", "{}", "{\"a\": 1}", "{\"hello\": {\"v\": 0}}"] {
        let after = set(before, &["hello", "v"], value.clone());
        assert_eq!(parse_text(&after)["hello"]["v"], value, "{before:?}");
    }
}

/// Editing a file this module wrote, again and again, never drifts into a shape
/// the parser refuses.
#[test]
fn a_sequence_of_edits_always_leaves_a_parseable_file() {
    let mut text = String::new();
    let steps: [(&[&str], Option<Value>); 8] = [
        (&["hello", "servers", "a"], Some(json!({"url": "1"}))),
        (&["hello", "servers", "b"], Some(json!({"url": "2"}))),
        (&["hello", "mode"], Some(json!("fast"))),
        (&["hello", "servers", "a"], None),
        (&["other", "k"], Some(json!([1, 2]))),
        (&["hello", "servers", "b", "url"], Some(json!("3"))),
        (&["hello", "mode"], None),
        (&["other", "k"], None),
    ];
    for (keys, change) in steps {
        text = match change {
            Some(value) => set(&text, keys, value),
            None => removed(&text, keys),
        };
        parse_jsonc(&text).unwrap_or_else(|error| panic!("{error} in\n{text}"));
    }
    assert_eq!(
        parse_text(&text),
        json!({"hello": {"servers": {"b": {"url": "3"}}}, "other": {}})
    );
}

#[test]
fn nesting_wraps_the_value_in_one_object_per_key_outermost_first() {
    assert_eq!(
        nest(&path(&["a", "b", "c"]), &json!(1)),
        json!({"a": {"b": {"c": 1}}})
    );
    assert_eq!(nest(&path(&["a"]), &json!([1])), json!({"a": [1]}));
    assert_eq!(
        nest(&[], &json!(7)),
        json!(7),
        "no keys leaves the value as it is"
    );
}

#[test]
fn pretty_lays_a_value_out_over_lines_with_two_space_indents() {
    assert_eq!(pretty(&json!({"a": [1]})), "{\n  \"a\": [\n    1\n  ]\n}");
    assert_eq!(pretty(&json!("x")), "\"x\"");
}

fn edit_value(path_to: &Path, lock_dir: Option<&Path>, keys: &[&str], value: Value) -> ConfigEdit {
    edit_setting(path_to, lock_dir, &path(keys), &Change::Set(value)).expect("the edit is made")
}

#[test]
fn edit_setting_creates_a_missing_file_privately_with_its_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("nested").join("config.json");

    let edit = edit_value(&file, None, &["hello", "mode"], json!("fast"));

    assert!(edit.changed);
    assert_eq!(edit.path, file);
    assert_eq!(
        parse_text(&fs::read_to_string(&file).unwrap()),
        json!({"$schema": "https://getservo.dev/config.json", "hello": {"mode": "fast"}})
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(file.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
}

#[test]
fn edit_setting_keeps_the_mode_an_existing_file_already_had() {
    let dir = tree(&[("config.json", "{}")]);
    let file = dir.path().join("config.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    }

    let edit = edit_value(&file, None, &["hello", "mode"], json!(1));

    assert!(edit.changed);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}

#[test]
fn edit_setting_a_remove_on_a_missing_file_leaves_it_and_its_directory_absent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("home/config.json");
    let locks = dir.path().join("locks");

    let edit = edit_setting(
        &file,
        Some(&locks),
        &path(&["hello", "mode"]),
        &Change::Remove,
    )
    .expect("a no-op");

    assert!(!edit.changed);
    assert_eq!(edit.path, file);
    assert!(!file.exists());
    assert!(!dir.path().join("home").exists(), "nothing is created");
    assert!(!locks.exists(), "and no lock is taken for nothing");
}

#[test]
fn edit_setting_the_value_already_there_reports_no_change_and_takes_no_lock() {
    let dir = tree(&[("config.json", "{\"hello\": {\"mode\": 1}}")]);
    let file = dir.path().join("config.json");
    let locks = dir.path().join("locks");

    let edit = edit_value(&file, Some(&locks), &["hello", "mode"], json!(1));

    assert!(!edit.changed);
    assert!(!locks.exists());
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{\"hello\": {\"mode\": 1}}"
    );
}

#[cfg(unix)]
#[test]
fn edit_setting_writes_through_a_symlinked_config() {
    use std::os::unix::fs::symlink;
    let dir = tree(&[("dotfiles/config.json", "{\"keep\": true}")]);
    let target = dir.path().join("dotfiles/config.json");
    let file = dir.path().join("config.json");
    symlink(&target, &file).expect("link");

    let edit = edit_value(&file, None, &["hello", "mode"], json!(1));

    assert!(edit.changed);
    assert_eq!(
        edit.path, file,
        "the report names the path it was asked about"
    );
    assert_eq!(fs::read_link(&file).expect("still a link"), target);
    assert_eq!(
        parse_text(&fs::read_to_string(&target).unwrap()),
        json!({"keep": true, "hello": {"mode": 1}})
    );
}

fn lock_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("the lock directory exists")
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn digest_of(target: &Path) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(canonical_parent(target).as_os_str().as_encoded_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn a_lock_dir_holds_the_lock_named_for_a_digest_of_the_target_and_none_sits_beside_it() {
    let dir = tree(&[("repo/.servo.json", "{}")]);
    let file = dir.path().join("repo/.servo.json");
    let locks = dir.path().join("state/locks");

    edit_value(&file, Some(&locks), &["hello", "mode"], json!(1));

    assert_eq!(
        lock_names(&locks),
        vec![format!("{}.lock", digest_of(&file))]
    );
    assert_eq!(
        lock_names(&dir.path().join("repo")),
        vec![".servo.json".to_owned()],
        "nothing is left beside the checked-in file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&locks).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(locks.join(format!("{}.lock", digest_of(&file))))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn without_a_lock_dir_the_lock_sits_beside_the_file() {
    let dir = tree(&[("config.json", "{}")]);
    let file = dir.path().join("config.json");

    edit_value(&file, None, &["hello", "mode"], json!(1));

    assert_eq!(
        lock_names(dir.path()),
        vec!["config.json".to_owned(), "config.json.lock".to_owned()]
    );
}

/// Two different files get two locks, so editing one never waits on the other.
#[test]
fn different_files_are_locked_apart_and_one_file_by_any_path_is_locked_together() {
    let dir = tree(&[("a/.servo.json", "{}"), ("b/.servo.json", "{}")]);
    let locks = dir.path().join("locks");
    let a = dir.path().join("a/.servo.json");
    let b = dir.path().join("b/.servo.json");

    edit_value(&a, Some(&locks), &["hello", "mode"], json!(1));
    edit_value(&b, Some(&locks), &["hello", "mode"], json!(1));
    let both = lock_names(&locks);
    assert_eq!(both.len(), 2, "{both:?}");
    assert_ne!(both[0], both[1]);

    edit_value(&a, Some(&locks), &["hello", "mode"], json!(2));
    assert_eq!(
        lock_names(&locks),
        both,
        "a second edit of the same file reuses its lock"
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_and_its_target_share_one_lock() {
    use std::os::unix::fs::symlink;
    let dir = tree(&[("dotfiles/config.json", "{}")]);
    let target = dir.path().join("dotfiles/config.json");
    let link = dir.path().join("config.json");
    symlink(&target, &link).expect("link");
    let locks = dir.path().join("locks");

    edit_value(&link, Some(&locks), &["hello", "mode"], json!(1));
    edit_value(&target, Some(&locks), &["hello", "mode"], json!(2));

    assert_eq!(
        lock_names(&locks),
        vec![format!("{}.lock", digest_of(&target))],
        "the lock is the file's, not the spelling's"
    );
}

#[cfg(unix)]
#[test]
fn edit_setting_waits_for_the_holder_of_its_lock_and_edits_what_it_left() {
    use nix::fcntl::{Flock, FlockArg};
    let dir = tree(&[("repo/.servo.json", "{}")]);
    let file = dir.path().join("repo/.servo.json");
    let locks = dir.path().join("locks");
    fs::create_dir_all(&locks).unwrap();
    let held = fs::File::create(locks.join(format!("{}.lock", digest_of(&file)))).unwrap();
    let held = Flock::lock(held, FlockArg::LockExclusive).expect("locked");

    let (edited, edited_locks) = (file.clone(), locks.clone());
    let edit = std::thread::spawn(move || {
        edit_setting(
            &edited,
            Some(&edited_locks),
            &path(&["hello", "mode"]),
            &Change::Set(json!(1)),
        )
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!edit.is_finished(), "the edit did not wait for the lock");
    fs::write(&file, r#"{"other": {"kept": true}}"#).expect("the other writer");
    drop(held);

    assert!(edit.join().expect("joins").expect("edits").changed);
    assert_eq!(
        parse_text(&fs::read_to_string(&file).unwrap()),
        json!({"other": {"kept": true}, "hello": {"mode": 1}}),
        "the edit was made on what the other writer left, not on what it read first"
    );
}

#[cfg(unix)]
#[test]
fn edit_setting_refuses_to_write_when_its_lock_dir_cannot_be_made() {
    let dir = tree(&[
        ("config.json", "{}"),
        ("blocker", "a file, not a directory"),
    ]);
    let file = dir.path().join("config.json");
    let locks = dir.path().join("blocker/locks");

    let error = edit_setting(
        &file,
        Some(&locks),
        &path(&["hello", "mode"]),
        &Change::Set(json!(1)),
    )
    .expect_err("no lock");

    assert!(error.problem().contains("lock"), "{}", error.problem());
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{}",
        "nothing was written"
    );
}

#[test]
fn edit_setting_reports_a_file_it_cannot_parse_and_leaves_it_alone() {
    let dir = tree(&[("config.json", "{ not json")]);
    let file = dir.path().join("config.json");

    let error = edit_setting(
        &file,
        None,
        &path(&["hello", "mode"]),
        &Change::Set(json!(1)),
    )
    .expect_err("invalid");

    assert!(
        error.problem().contains("not valid JSONC"),
        "{}",
        error.problem()
    );
    assert_eq!(error.source(), Some(file.to_string_lossy().as_ref()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");
    assert_eq!(
        lock_names(dir.path()),
        vec!["config.json".to_owned()],
        "no lock taken"
    );
}

#[test]
fn edit_setting_reports_a_path_that_is_a_directory_as_unreadable() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("config.json");
    fs::create_dir(&file).expect("a directory takes the file's place");

    let error = edit_setting(
        &file,
        None,
        &path(&["hello", "mode"]),
        &Change::Set(json!(1)),
    )
    .expect_err("unreadable");

    assert!(
        error.problem().contains("could not be read"),
        "{}",
        error.problem()
    );
}

#[test]
fn edit_setting_names_the_key_when_the_path_runs_into_a_non_object() {
    let dir = tree(&[("config.json", "{\"hello\": {\"servers\": 3}}")]);
    let file = dir.path().join("config.json");

    let error = edit_setting(
        &file,
        None,
        &path(&["hello", "servers", "github"]),
        &Change::Set(json!(1)),
    )
    .expect_err("servers is a number");

    assert_eq!(error.problem(), "servers is not an object");
    assert!(
        error.hint().contains("make servers an object"),
        "{}",
        error.hint()
    );
    assert_eq!(error.source(), Some(file.to_string_lossy().as_ref()));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{\"hello\": {\"servers\": 3}}"
    );
}

#[test]
fn duplicate_properties_edit_and_remove_the_effective_last_property() {
    let before = r#"{"hello":{"mode":"first","mode":"second"},"hello":{"mode":"older"}}"#;
    let after = set(before, &["hello", "mode"], json!("new"));
    assert_eq!(parse_text(&after), json!({"hello": {"mode": "new"}}));
    let gone = removed(
        r#"{"hello":{"mode":"first"},"hello":{"mode":"second"}}"#,
        &["hello", "mode"],
    );
    assert_eq!(parse_text(&gone), json!({"hello": {}}));
    let gone = removed(r#"{"hello":1,"hello":2}"#, &["hello"]);
    assert_eq!(parse_text(&gone), json!({}));

    let before = r#"{"jobs":{"disabled":false},"jobs":{"disabled":true}}"#;
    let after = edited(before, "jobs", false);
    assert_eq!(parse_text(&after), json!({"jobs": {}}));
    let before = r#"{"jobs":{"disabled":false},"jobs":{"disabled":false}}"#;
    let after = edited(before, "jobs", true);
    assert_eq!(parse_text(&after), json!({"jobs": {"disabled": true}}));
}

include!("../../../../testing/project-walk/cases.rs");

#[test]
fn the_project_file_walk_matches_the_cases_shared_with_the_sandbox() {
    for case in WALK_CASES {
        let tree = tempfile::tempdir().expect("temp dir");
        let (cwd, applies) = lay_out(tree.path(), case);

        assert_eq!(project_files(&cwd), applies, "{}", case.name);
    }
}

#[test]
fn a_config_file_past_the_limit_is_refused_unread() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    let file = fs::File::create(&path).expect("made");
    file.set_len(MOST_WRITTEN + 1).expect("grown");
    let error = parse_file(&path).expect_err("too large");
    assert!(error.to_string().contains("4194304 bytes"), "{error}");
    assert!(error.hint().contains("smaller"), "{error}");
}

include!("../../../../testing/jsonc/cases.rs");

#[test]
fn a_config_is_read_in_the_dialect_it_shares_with_the_keybinds_file() {
    for (text, is_read) in JSONC_CASES {
        assert_eq!(parse_jsonc(text).is_ok(), *is_read, "{text}");
    }
}
