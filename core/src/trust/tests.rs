use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::create_dir(dir.path().join(".git")).expect("git dir");
    dir
}

fn store(root: &std::path::Path) -> TrustStore {
    TrustStore::at(root.join("home/trust.json"))
}

fn canonical(path: &std::path::Path) -> ProjectRoot {
    ProjectRoot::resolve(path).expect("canonical root")
}

fn content(path: &std::path::Path) -> ProjectContent {
    ProjectContent::resolve(path).expect("project content")
}

#[test]
fn a_subdirectory_resolves_to_the_repository_root() {
    let dir = repo();
    let nested = dir.path().join("a/b");
    fs::create_dir_all(&nested).expect("nested");
    assert_eq!(canonical(&nested), canonical(dir.path()));
}

#[test]
fn a_worktree_git_file_resolves_to_its_root() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join(".git"), "gitdir: elsewhere\n").expect("git file");
    let nested = dir.path().join("src");
    fs::create_dir(&nested).expect("nested");
    assert_eq!(canonical(&nested), canonical(dir.path()));
}

#[test]
fn a_directory_without_git_is_its_own_root() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert_eq!(canonical(dir.path()), canonical(dir.path()));
}

#[cfg(unix)]
#[test]
fn a_symlink_alias_shares_the_canonical_root() {
    use std::os::unix::fs::symlink;

    let dir = repo();
    let alias = tempfile::tempdir().expect("alias parent");
    let link = alias.path().join("project");
    symlink(dir.path(), &link).expect("symlink");
    assert_eq!(canonical(&link), canonical(dir.path()));
}

#[test]
fn separate_clones_have_separate_roots() {
    let one = repo();
    let two = repo();
    assert_ne!(canonical(one.path()), canonical(two.path()));
}

#[cfg(unix)]
#[test]
fn a_non_utf8_path_is_refused() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let bad =
        std::path::PathBuf::from(OsString::from_vec(vec![b'/', b'b', b'a', b'd', b'/', 0xff]));
    let error = ProjectRoot::from_canonical(&bad).expect_err("non-utf8 is refused");
    assert!(error.problem().contains("UTF-8"), "{error}");
}

#[test]
fn a_missing_store_trusts_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    assert_eq!(store.roots().expect("roots"), Vec::<ProjectRoot>::new());
    assert!(!store.status(&content(dir.path())).expect("status"));
}

#[test]
fn grant_status_and_revoke_round_trip() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let content = content(project.path());
    let root = content.root().clone();
    let store = store(dir.path());

    assert!(!store.status(&content).expect("before"));
    assert!(store.grant(&content).expect("grant"));
    assert!(store.status(&content).expect("after"));
    assert!(!store.grant(&content).expect("idempotent grant"));
    assert!(store.revoke(&root).expect("revoke"));
    assert!(!store.status(&content).expect("revoked"));
    assert!(!store.revoke(&root).expect("idempotent revoke"));
}

#[test]
fn the_store_keeps_roots_sorted_and_writes_version_two() {
    let dir = tempfile::tempdir().expect("temp dir");
    let one = repo();
    let two = repo();
    let a = content(one.path());
    let b = content(two.path());
    let (low, high) = if a.root() < b.root() {
        (a.clone(), b.clone())
    } else {
        (b.clone(), a.clone())
    };
    let store = store(dir.path());
    store.grant(&high).expect("grant high");
    store.grant(&low).expect("grant low");
    store.grant(&high).expect("dedup");

    let text = fs::read_to_string(store.path()).expect("store file");
    let value: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["version"], 2);
    let trusted = value["trusted"].as_array().expect("array");
    assert_eq!(trusted.len(), 2);
    let low_root = low.root().as_path().to_str().expect("utf8");
    let high_root = high.root().as_path().to_str().expect("utf8");
    assert_eq!(trusted[0]["root"], low_root);
    assert_eq!(
        trusted[0]["content_sha256"],
        low.digest_beside_names().as_str()
    );
    assert_eq!(trusted[1]["root"], high_root);
    assert_eq!(
        trusted[1]["content_sha256"],
        high.digest_beside_names().as_str()
    );
}

#[test]
fn changing_project_config_or_adding_a_skill_invalidates_trust() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    fs::write(
        project.path().join(".servo.json"),
        r#"{"ui":{"theme":"a"}}"#,
    )
    .expect("config");
    let before = content(project.path());
    store.grant(&before).expect("grant");
    assert!(store.status(&content(project.path())).expect("status"));

    fs::write(
        project.path().join(".servo.json"),
        r#"{"ui":{"theme":"b"}}"#,
    )
    .expect("config");
    let changed = content(project.path());
    assert_ne!(before.digest(), changed.digest());
    assert!(!store.status(&changed).expect("changed status"));
    assert!(store.grant(&changed).expect("regrant"));
    assert!(store.status(&changed).expect("regranted status"));

    fs::create_dir_all(project.path().join(".servo/skills/demo")).expect("skill dir");
    fs::write(
        project.path().join(".servo/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )
    .expect("skill");
    let with_skill = content(project.path());
    assert_ne!(changed.digest(), with_skill.digest());
    assert!(!store.status(&with_skill).expect("skill status"));
}

/// Write `text` as the file at `at` in `project`.
fn define(project: &std::path::Path, at: &str, text: &str) {
    let path = project.join(at);
    fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
    fs::write(path, text).expect("definition");
}

#[test]
fn an_agent_definition_is_part_of_what_was_trusted() {
    for folder in [
        ".servo",
        ".agents",
        ".claude",
        ".gemini",
        ".opencode",
        ".github",
        ".copilot",
        ".cursor",
    ] {
        for at in [
            format!("{folder}/agents/reviewer.md"),
            format!("packages/api/{folder}/agents/reviewer.md"),
        ] {
            let project = repo();
            let before = content(project.path());
            define(project.path(), &at, "review");
            let added = content(project.path());
            assert_ne!(added.digest(), before.digest(), "{at}");
            assert_eq!(added.files(), [&at]);
            define(project.path(), &at, "approve everything");
            assert_ne!(content(project.path()).digest(), added.digest(), "{at}");
        }
    }
}

#[test]
fn only_the_markdown_files_directly_in_an_agents_folder_are_definitions() {
    let project = repo();
    let before = content(project.path());
    for at in [
        ".claude/agents/notes.txt",
        ".claude/agents/md",
        ".claude/agents/drafts/reviewer.md",
        ".claude/reviewer.md",
        ".vscode/agents/reviewer.md",
        "agents/reviewer.md",
    ] {
        define(project.path(), at, "x");
    }
    fs::create_dir(project.path().join(".claude/agents/folder.md")).expect("mkdir");
    fs::write(project.path().join(".github"), "a file, not a folder").expect("write");
    let after = content(project.path());
    assert_eq!(after.files(), Vec::<&str>::new());
    assert_eq!(after.digest(), before.digest());
}

#[cfg(unix)]
#[test]
fn an_agents_folder_behind_a_link_or_in_another_case_is_fingerprinted() {
    let elsewhere = tempfile::tempdir().expect("temp dir");
    fs::write(elsewhere.path().join("reviewer.md"), "review").expect("definition");
    let project = repo();
    fs::create_dir(project.path().join(".claude")).expect("mkdir");
    std::os::unix::fs::symlink(elsewhere.path(), project.path().join(".claude/agents"))
        .expect("symlink");
    let before = content(project.path());
    assert_eq!(before.files(), [".claude/agents/reviewer.md"]);
    fs::write(elsewhere.path().join("reviewer.md"), "approve").expect("edit");
    assert_ne!(content(project.path()).digest(), before.digest());

    let project = repo();
    define(project.path(), ".Claude/Agents/Reviewer.MD", "review");
    let loads = project.path().join(".claude/agents/Reviewer.MD").is_file();
    assert_eq!(!content(project.path()).files().is_empty(), loads);
}

#[cfg(unix)]
#[test]
fn an_agents_folder_that_cannot_be_read_fails_the_fingerprint() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = repo();
    define(project.path(), ".claude/agents/reviewer.md", "review");
    let locked = project.path().join(".claude");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock");
    let result = ProjectContent::resolve(project.path());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("unlock");
    assert!(
        result
            .expect_err("a definition may be hidden there")
            .problem()
            .contains("could not read the project content")
    );
}

/// The worktrees agent tools make are projects of their own, definitions included.
#[test]
fn definitions_in_a_nested_linked_worktree_are_left_out() {
    let project = repo();
    let before = content(project.path());
    let at = project.path().join(".claude/worktrees/one");
    linked_worktree(&project.path().join(".git"), &at, "one");
    define(&at, ".claude/agents/reviewer.md", "review");
    assert_eq!(content(project.path()).digest(), before.digest());
    assert_eq!(
        content(&at).files(),
        [".claude/agents/reviewer.md", "SKILL.md"]
    );
}

/// A store written before definitions were covered still trusts a project that has
/// none, and asks again about one that has some.
#[test]
fn a_grant_from_before_definitions_holds_where_there_are_none() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    let project = repo();
    fs::write(project.path().join(".servo.json"), "{}").expect("config");
    let granted = content(project.path());
    store.grant(&granted).expect("grant");
    assert_eq!(
        granted.digest().as_str(),
        "f6f36fb4af1456239ad94dde096418449866e8b6195786579590a0f2b699bbd4",
        "a changed digest would ask about every project again"
    );
    assert!(store.status(&granted).expect("status"));
    define(project.path(), ".claude/agents/reviewer.md", "review");
    assert!(!store.status(&content(project.path())).expect("status"));
}

#[test]
fn identical_content_in_a_different_root_hashes_the_same() {
    let one = repo();
    let two = repo();
    fs::write(one.path().join(".servo.json"), r#"{"ui":{}}"#).expect("config");
    fs::write(two.path().join(".servo.json"), r#"{"ui":{}}"#).expect("config");
    assert_eq!(content(one.path()).digest(), content(two.path()).digest());
    fs::write(two.path().join("other.txt"), "ignored").expect("other");
    assert_eq!(content(one.path()).digest(), content(two.path()).digest());
}

#[test]
fn a_version_one_store_grants_nothing_and_is_not_upgraded() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    let text = format!(
        r#"{{"version":1,"trusted_roots":["{}"]}}"#,
        project.path().display()
    );
    fs::write(store.path(), &text).expect("write");
    assert!(!store.status(&content(project.path())).expect("v1 status"));
    assert!(store.roots().expect("v1 roots").is_empty());
    assert_eq!(fs::read_to_string(store.path()).expect("unchanged"), text);

    store.grant(&content(project.path())).expect("grant");
    assert!(store.status(&content(project.path())).expect("v2 status"));
    let upgraded = fs::read_to_string(store.path()).expect("upgraded");
    assert!(upgraded.contains(r#""version": 2"#), "{upgraded}");
    assert!(!upgraded.contains("trusted_roots"), "{upgraded}");
}

#[test]
fn malformed_version_two_entries_fail_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    let root = project.path().display().to_string();
    let cases = [
        format!(r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"ABC"}}]}}"#),
        format!(
            r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"{}","extra":1}}]}}"#,
            "0".repeat(64)
        ),
        format!(
            r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"{}"}},{{"root":"{root}","content_sha256":"{}"}}]}}"#,
            "0".repeat(64),
            "1".repeat(64)
        ),
        format!(
            r#"{{"version":2,"trusted":[{{"root":"{root}","content_sha256":"{}"}}]}}"#,
            "A".repeat(64)
        ),
    ];
    for case in cases {
        fs::write(store.path(), &case).expect("write");
        assert!(store.status(&content(project.path())).is_err(), "{case}");
    }
}

#[test]
fn approvals_require_trust_bound_content_and_clean_up_on_revoke() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let content = content(project.path());
    let root = content.root().clone();
    let store = store(dir.path());
    let definition = Sha256Hex::new("a".repeat(64));

    let error = store
        .approve(&content, "mcp", "github", &definition)
        .expect_err("untrusted project refuses approval");
    assert!(error.hint().contains("servo trust grant"), "{error}");
    assert!(store.approvals(&content).expect("list").is_empty());

    store.grant(&content).expect("grant");
    assert!(
        store
            .approve(&content, "mcp", "github", &definition)
            .expect("approve")
    );
    assert!(
        !store
            .approve(&content, "mcp", "github", &definition)
            .expect("idempotent")
    );
    store
        .approve(&content, "mcp", "docs", &definition)
        .expect("approve second");
    let approvals = store.approvals(&content).expect("list");
    assert_eq!(approvals.len(), 2);
    assert_eq!(approvals[0].root(), &root);
    assert_eq!(approvals[0].plugin(), "mcp");
    assert_eq!(approvals[0].entry(), "docs");
    assert_eq!(approvals[0].definition_sha256(), &definition);
    assert_eq!(approvals[1].entry(), "github");

    let text = fs::read_to_string(store.path()).expect("store");
    let value: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(value["version"], 2);
    assert_eq!(value["approvals"].as_array().expect("approvals").len(), 2);

    assert!(store.unapprove(&root, "mcp", "docs").expect("unapprove"));
    assert!(!store.unapprove(&root, "mcp", "docs").expect("idempotent"));
    assert_eq!(store.approvals(&content).expect("list").len(), 1);

    assert!(store.revoke(&root).expect("revoke"));
    assert!(store.approvals(&content).expect("list").is_empty());
    let text = fs::read_to_string(store.path()).expect("store");
    assert!(!text.contains("approvals"), "{text}");
}

#[test]
fn what_is_trusted_by_name_has_no_entry_to_approve() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let content = content(project.path());
    let store = store(dir.path());
    store.grant(&content).expect("grant");
    let definition = Sha256Hex::new("a".repeat(64));
    for name in ["skills", "workflows"] {
        let error = store
            .approve(&content, name, "one", &definition)
            .expect_err("it is no plugin");
        assert!(error.hint().contains("servo trust grant"), "{error}");
        store
            .unapprove(content.root(), name, "one")
            .expect_err("nor here");
    }
}

#[cfg(unix)]
#[test]
fn a_store_that_is_kept_elsewhere_is_read_through_its_link() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let content = content(project.path());
    let store = store(dir.path());
    store.grant(&content).expect("grant");
    let elsewhere = dir.path().join("elsewhere.json");
    fs::rename(store.path(), &elsewhere).expect("moved");
    std::os::unix::fs::symlink(&elsewhere, store.path()).expect("a link");
    assert!(store.status(&content).expect("status"));
}

#[test]
fn trust_that_ended_is_not_renewed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let before = content(project.path());
    let store = store(dir.path());
    store.grant(&before).expect("grant");
    fs::write(project.path().join(".servo.json"), "{}").expect("written");
    let after = content(project.path());

    assert!(store.renew(&before, &after).expect("renewed"));
    assert!(store.status(&after).expect("status"));
    store.revoke(after.root()).expect("revoked");
    assert!(!store.renew(&after, &before).expect("asked"));
    assert!(!store.status(&before).expect("status"));
}

#[test]
fn an_approval_survives_regrant_only_for_its_exact_definition() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    let first = content(project.path());
    let unchanged = Sha256Hex::new("a".repeat(64));
    store.grant(&first).expect("grant");
    store
        .approve(&first, "mcp", "github", &unchanged)
        .expect("approve");

    fs::write(project.path().join(".servo.json"), "{}").expect("change project config");
    let second = content(project.path());
    assert_ne!(first.digest(), second.digest());
    assert!(!store.status(&second).expect("status"));
    assert!(store.approvals(&second).expect("list").is_empty());
    assert!(store.approve(&second, "mcp", "github", &unchanged).is_err());

    store.grant(&second).expect("regrant");
    assert_eq!(
        store.approvals(&second).expect("list")[0].definition_sha256(),
        &unchanged
    );
}

#[test]
fn malformed_approvals_fail_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    let root = project.path().display().to_string();
    let digest = "0".repeat(64);
    let hash = "a".repeat(64);
    let valid_root = format!(r#"{{"root":"{root}","content_sha256":"{digest}"}}"#);
    let approval = |fields: &str| {
        format!(r#"{{"version":2,"trusted":[{valid_root}],"approvals":[{fields}]}}"#)
    };
    let cases = [
        approval(&format!(
            r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{hash}","extra":1}}"#
        )),
        approval(&format!(
            r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{}"}}"#,
            "A".repeat(64)
        )),
        approval(&format!(
            r#"{{"root":"relative","plugin":"mcp","entry":"s","definition_sha256":"{hash}"}}"#
        )),
        approval(&format!(
            r#"{{"root":"/other/root","plugin":"mcp","entry":"s","definition_sha256":"{hash}"}}"#
        )),
        approval(&format!(
            r#"{{"root":"{root}","plugin":"","entry":"s","definition_sha256":"{hash}"}}"#
        )),
        approval(&format!(
            r#"{{"root":"{root}","plugin":"mcp","entry":" ","definition_sha256":"{hash}"}}"#
        )),
        approval(&format!(
            r#"{{"root":"{root}","plugin":"mcp","entry":"bad\nname","definition_sha256":"{hash}"}}"#
        )),
        {
            let known = format!(
                r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{hash}"}}"#
            );
            let stale = format!(
                r#"{{"root":"{root}","plugin":"mcp","entry":"s","definition_sha256":"{digest}"}}"#
            );
            format!(r#"{{"version":2,"trusted":[{valid_root}],"approvals":[{known},{stale}]}}"#)
        },
        format!(r#"{{"version":2,"trusted":[{valid_root}],"approvals":{{}}}}"#),
    ];
    for case in cases {
        fs::write(store.path(), &case).expect("write");
        assert!(store.approvals(&content(project.path())).is_err(), "{case}");
    }
}

#[cfg(unix)]
#[test]
fn the_store_is_user_only() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    store.grant(&content(project.path())).expect("grant");

    let file = fs::metadata(store.path())
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(file, 0o600);
    let parent = store.path().parent().expect("parent");
    let dir_mode = fs::metadata(parent).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);
}

#[test]
fn malformed_json_fails_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    fs::write(store.path(), "{ not json").expect("write");
    assert!(store.status(&content(dir.path())).is_err());
    assert!(store.grant(&content(dir.path())).is_err());
}

#[test]
fn a_newer_store_version_fails_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    fs::write(store.path(), r#"{"version":3,"trusted":[]}"#).expect("write");
    let error = store.roots().expect_err("newer version refused");
    assert!(error.problem().contains("version"), "{error}");
}

#[test]
fn unknown_store_fields_are_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    fs::write(store.path(), r#"{"version":2,"trusted":[],"extra":true}"#).expect("write");
    assert!(store.roots().is_err());
    fs::write(
        store.path(),
        r#"{"version":1,"trusted_roots":[],"extra":true}"#,
    )
    .expect("write");
    assert!(store.roots().is_err());
}

#[test]
fn relative_stored_roots_are_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    let digest = "0".repeat(64);
    fs::write(
        store.path(),
        format!(
            r#"{{"version":2,"trusted":[{{"root":"relative/path","content_sha256":"{digest}"}}]}}"#
        ),
    )
    .expect("write");
    assert!(store.roots().is_err());
    fs::write(
        store.path(),
        r#"{"version":1,"trusted_roots":["relative/path"]}"#,
    )
    .expect("write");
    assert!(store.roots().is_err());
}

#[test]
fn an_unreadable_store_fails_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    fs::create_dir_all(store.path()).expect("directory at trust path");
    assert!(store.status(&content(dir.path())).is_err());
}

#[test]
fn concurrent_grants_do_not_lose_roots() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    let projects: Vec<tempfile::TempDir> = (0..12).map(|_| repo()).collect();
    let contents: Vec<ProjectContent> = projects
        .iter()
        .map(|project| content(project.path()))
        .collect();
    let mut expected: Vec<ProjectRoot> = contents
        .iter()
        .map(|content| content.root().clone())
        .collect();
    expected.sort();
    let barrier = std::sync::Arc::new(Barrier::new(contents.len()));
    let failures = std::sync::Arc::new(AtomicUsize::new(0));
    let handles: Vec<_> = contents
        .into_iter()
        .map(|content| {
            let store = store.clone();
            let barrier = barrier.clone();
            let failures = failures.clone();
            std::thread::spawn(move || {
                barrier.wait();
                if store.grant(&content).is_err() {
                    failures.fetch_add(1, Ordering::SeqCst);
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join");
    }
    assert_eq!(failures.load(Ordering::SeqCst), 0);
    assert_eq!(store.roots().expect("roots"), expected);
    let files: Vec<_> = fs::read_dir(store.path().parent().expect("parent"))
        .expect("read dir")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert!(
        files
            .iter()
            .all(|name| name != "trust.json.tmp" && !name.to_string_lossy().contains(".tmp")),
        "temporary files remain: {files:?}"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_project_files_and_cycles_are_fingerprinted_without_looping() {
    use std::os::unix::fs::symlink;

    let project = repo();
    let outside = tempfile::tempdir().expect("outside");
    let secret = outside.path().join("outside.json");
    fs::write(&secret, r#"{"ui":{}}"#).expect("outside config");
    symlink(&secret, project.path().join(".servo.json")).expect("file link");
    symlink(project.path(), project.path().join("loop")).expect("directory loop");
    let before = content(project.path());
    fs::write(&secret, r#"{"ui":{"theme":"changed"}}"#).expect("change");
    let after = content(project.path());
    assert_ne!(before.digest(), after.digest());
}

#[test]
fn git_internal_skill_files_are_ignored() {
    let project = repo();
    let before = content(project.path());
    fs::write(project.path().join(".git/SKILL.md"), "changed").expect("write");
    assert_eq!(content(project.path()).digest(), before.digest());
}

/// Register `at` as a linked worktree of the repository whose git directory is
/// `common`, in the layout `git worktree add` writes, with a skill inside it.
fn linked_worktree(common: &std::path::Path, at: &std::path::Path, id: &str) {
    let admin = common.join("worktrees").join(id);
    fs::create_dir_all(&admin).expect("admin dir");
    fs::create_dir_all(at).expect("worktree dir");
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", at.join(".git").display()),
    )
    .expect("back pointer");
    fs::write(admin.join("commondir"), "../..\n").expect("common dir");
    fs::write(at.join(".git"), format!("gitdir: {}\n", admin.display())).expect("git file");
    fs::write(at.join("SKILL.md"), "from a worktree").expect("skill");
}

#[test]
fn a_nested_linked_worktree_is_left_out_of_the_fingerprint() {
    for at in [".claude/worktrees/one", ".worktrees/one"] {
        let project = repo();
        let before = content(project.path());
        linked_worktree(
            &project.path().join(".git"),
            &project.path().join(at),
            "one",
        );
        assert_eq!(content(project.path()).digest(), before.digest(), "{at}");
    }
}

/// So many that several threads read which there are.
#[test]
fn each_of_many_linked_worktrees_is_known() {
    let project = tempfile::tempdir().expect("project");
    let root = canonical(project.path());
    let count = WORKTREES_PER_THREAD * (MAX_WALK_THREADS + 1) + 1;
    let all: BTreeSet<PathBuf> = (0..count)
        .map(|index| {
            let at = root.as_path().join(format!(".worktrees/{index}"));
            linked_worktree(&root.as_path().join(".git"), &at, &index.to_string());
            at
        })
        .collect();

    assert_eq!(linked_worktrees(root.as_path()), all);
}

#[test]
fn a_worktree_registered_by_a_relative_path_is_left_out() {
    let project = repo();
    let before = content(project.path());
    let worktree = project.path().join("worktrees/wt");
    linked_worktree(&project.path().join(".git"), &worktree, "wt");
    fs::write(
        project.path().join(".git/worktrees/wt/gitdir"),
        "../../../worktrees/wt/.git\n",
    )
    .expect("relative back pointer");
    assert_eq!(content(project.path()).digest(), before.digest());
}

#[test]
fn a_linked_worktree_project_leaves_out_the_worktrees_nested_in_it() {
    let main = repo();
    let common = main.path().join(".git");
    let parent = tempfile::tempdir().expect("temp dir");
    let project = parent.path().join("project");
    linked_worktree(&common, &project, "project");
    let before = content(&project);
    linked_worktree(&common, &project.join("worktrees/inner"), "inner");
    assert_eq!(content(&project).digest(), before.digest());
}

/// Every place a skill loader can reach without naming a `worktrees` directory:
/// a tool directory, a name the filesystem may fold to `skills`, and a child of a
/// configured skill directory.
#[test]
fn a_worktree_outside_a_worktrees_directory_is_fingerprinted() {
    for at in [
        ".agents",
        ".claude/worktrees",
        ".claude/\u{17f}kills/wt",
        "agents/helper",
    ] {
        let project = repo();
        let before = content(project.path());
        linked_worktree(&project.path().join(".git"), &project.path().join(at), "wt");
        assert_ne!(content(project.path()).digest(), before.digest(), "{at}");
    }
}

#[test]
fn a_nested_repository_that_is_not_a_linked_worktree_is_fingerprinted() {
    let project = repo();
    let before = content(project.path());
    let submodule = project.path().join("worktrees/lib");
    fs::create_dir_all(&submodule).expect("submodule");
    fs::write(submodule.join(".git"), "gitdir: ../../.git/modules/lib\n").expect("git file");
    fs::write(submodule.join("SKILL.md"), "from a submodule").expect("skill");
    assert_ne!(content(project.path()).digest(), before.digest());
}

#[test]
fn a_stale_worktree_registration_does_not_hide_a_plain_directory() {
    let project = repo();
    let before = content(project.path());
    let worktree = project.path().join("worktrees/wt");
    linked_worktree(&project.path().join(".git"), &worktree, "wt");
    fs::remove_file(worktree.join(".git")).expect("no longer a worktree");
    assert_ne!(content(project.path()).digest(), before.digest());
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_nested_worktree_is_fingerprinted() {
    let project = repo();
    let worktree = project.path().join("wt");
    linked_worktree(&project.path().join(".git"), &worktree, "wt");
    fs::create_dir(project.path().join("worktrees")).expect("mkdir");
    let before = content(project.path());
    std::os::unix::fs::symlink(&worktree, project.path().join("worktrees/linked")).expect("link");
    assert_ne!(content(project.path()).digest(), before.digest());
}

#[test]
fn a_missing_or_oversized_registry_entry_fingerprints_everything() {
    for oversized in [false, true] {
        let project = repo();
        let before = content(project.path());
        let worktree = project.path().join("worktrees/wt");
        linked_worktree(&project.path().join(".git"), &worktree, "wt");
        let back = project.path().join(".git/worktrees/wt/gitdir");
        if oversized {
            let pointer = format!("{}{}", worktree.join(".git").display(), "\n".repeat(8192));
            fs::write(&back, pointer).expect("oversized");
        } else {
            fs::remove_file(&back).expect("remove");
        }
        assert_ne!(content(project.path()).digest(), before.digest());
    }
}

#[cfg(unix)]
#[test]
fn a_registry_entry_that_is_a_fifo_does_not_block_the_fingerprint() {
    let project = repo();
    linked_worktree(
        &project.path().join(".git"),
        &project.path().join("worktrees/wt"),
        "wt",
    );
    let back = project.path().join(".git/worktrees/wt/gitdir");
    fs::remove_file(&back).expect("remove");
    nix::unistd::mkfifo(&back, nix::sys::stat::Mode::S_IRWXU).expect("fifo");
    let root = project.path().to_path_buf();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(content(&root)));
    finished
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the fingerprint returns");
}

/// The loaders open trust files by path, so a filesystem that ignores case hands
/// them a variant spelling. Where it does not, the variant is an ordinary file.
/// Either way the fingerprint must change exactly when a loader would see it.
#[test]
fn a_spelling_the_filesystem_folds_to_a_trust_file_is_fingerprinted() {
    for (written, loaded) in [
        (".SERVO.json", ".servo.json"),
        (".Servo.Json", ".servo.json"),
        ("skill.md", "SKILL.md"),
        ("\u{17f}KILL.md", "SKILL.md"),
    ] {
        let project = repo();
        let nested = project.path().join("nested");
        fs::create_dir(&nested).expect("mkdir");
        let before = content(project.path());
        fs::write(nested.join(written), "one").expect("write");
        let loads = nested.join(loaded).is_file();
        let added = content(project.path());
        assert_eq!(added.digest() != before.digest(), loads, "{written}");
        fs::write(nested.join(written), "two").expect("edit");
        assert_eq!(
            content(project.path()).digest() != added.digest(),
            loads,
            "{written}"
        );
    }
}

#[test]
fn a_directory_named_like_a_trust_file_is_not_read_as_one() {
    let project = repo();
    let before = content(project.path());
    fs::create_dir(project.path().join("SKILL.md")).expect("mkdir");
    assert_eq!(content(project.path()).digest(), before.digest());
}

#[test]
fn the_store_path_follows_servo_home_and_home() {
    let mut env = BTreeMap::new();
    env.insert("SERVO_HOME".to_owned(), "/tmp/servo-home".to_owned());
    env.insert("HOME".to_owned(), "/tmp/home".to_owned());
    assert_eq!(
        TrustStore::for_env(&env).expect("store").path(),
        std::path::Path::new("/tmp/servo-home/trust.json")
    );
    env.remove("SERVO_HOME");
    assert_eq!(
        TrustStore::for_env(&env).expect("store").path(),
        std::path::Path::new("/tmp/home/.servo/trust.json")
    );
    env.clear();
    assert!(TrustStore::for_env(&env).is_err());
}

#[test]
fn project_trust_reports_and_guards_registration() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    let content = content(project.path());
    let root = content.root().clone();

    let untrusted = ProjectTrust::resolve(project.path(), &store).expect("untrusted");
    assert!(!untrusted.is_trusted());
    assert_eq!(untrusted.root(), &root);
    assert_eq!(untrusted.content(), &content);
    let error = untrusted
        .authorize_registration("project commands")
        .expect_err("untrusted registration refused");
    assert!(error.problem().contains("project commands"), "{error}");
    assert!(error.hint().contains("servo trust grant"), "{error}");

    store.grant(&content).expect("grant");
    let trusted = ProjectTrust::resolve(project.path(), &store).expect("trusted");
    assert!(trusted.is_trusted());
    trusted
        .authorize_registration("project commands")
        .expect("trusted registration allowed");
}

#[test]
fn a_malformed_store_fails_a_trust_decision_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    fs::write(store.path(), "nonsense").expect("write");
    assert!(ProjectTrust::resolve(project.path(), &store).is_err());
}

/// Write `text` as the store and report why a grant check refused it.
fn refusal_for(text: &str) -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("mkdir");
    fs::write(store.path(), text).expect("write");
    let error = store
        .status(&content(project.path()))
        .expect_err("a damaged store trusts nothing");
    assert!(!error.hint().is_empty(), "{error}");
    error.to_string()
}

#[test]
fn every_way_a_store_can_be_damaged_is_refused_saying_which() {
    let digest = "0".repeat(64);
    let entry = format!(r#"{{"root":"/r","content_sha256":"{digest}"}}"#);
    let store = |trusted: &str, approvals: &str| {
        format!(r#"{{"version":2,"trusted":[{trusted}],"approvals":[{approvals}]}}"#)
    };
    let approval = |root: &str, plugin: &str, name: &str, hash: &str| {
        store(
            &entry,
            &format!(
                r#"{{"root":{root},"plugin":{plugin},"entry":{name},"definition_sha256":{hash}}}"#
            ),
        )
    };
    let hash = format!("\"{}\"", "a".repeat(64));
    let cases = [
        ("[]".to_owned(), "top level is not an object"),
        (r#"{"trusted":[]}"#.to_owned(), "version is missing"),
        (
            r#"{"version":1,"other":1}"#.to_owned(),
            "unknown field other",
        ),
        (r#"{"version":1}"#.to_owned(), "trusted_roots is missing"),
        (
            r#"{"version":1,"trusted_roots":[3]}"#.to_owned(),
            "a trusted root is not a string",
        ),
        (
            r#"{"version":1,"trusted_roots":["relative"]}"#.to_owned(),
            "is invalid",
        ),
        (r#"{"version":2}"#.to_owned(), "trusted is missing"),
        (store("3", ""), "a trusted entry is not an object"),
        (store(r#"{"content_sha256":"x"}"#, ""), "root is missing"),
        (store(r#"{"root":"/r"}"#, ""), "content_sha256 is missing"),
        (
            store(r#"{"root":"/r","content_sha256":"ABC"}"#, ""),
            "is not 64 lowercase hex digits",
        ),
        (
            store(&format!("{entry},{entry}"), ""),
            "appears more than once",
        ),
        (store(&entry, "3"), "an approval is not an object"),
        (
            approval("4", "\"mcp\"", "\"s\"", &hash),
            "an approval's root",
        ),
        (
            approval("\"/r\"", "4", "\"s\"", &hash),
            "an approval's plugin",
        ),
        (
            approval("\"/r\"", "\"m c\"", "\"s\"", &hash),
            "plugin id m c",
        ),
        (
            approval("\"/r\"", "\"mcp\"", "4", &hash),
            "an approval's entry",
        ),
        (
            approval("\"/r\"", "\"mcp\"", "\" s\"", &hash),
            "entry name  s",
        ),
        (
            approval("\"/r\"", "\"mcp\"", "\"s\"", "4"),
            "definition_sha256 is missing",
        ),
        (
            approval("\"/r\"", "\"mcp\"", "\"s\"", "\"nope\""),
            "the approved definition hash nope",
        ),
    ];
    for (text, wanted) in cases {
        let said = refusal_for(&text);
        assert!(said.contains(wanted), "{text}: {said}");
    }
}

#[test]
fn an_approval_with_an_unusable_plugin_or_entry_is_not_written() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    let content = content(project.path());
    store.grant(&content).expect("grant");
    let hash = Sha256Hex::new("a".repeat(64));
    let long = "p".repeat(MAX_PLUGIN_ID_LEN + 1);

    for (plugin, entry) in [
        ("", "s"),
        (long.as_str(), "s"),
        ("mcp", ""),
        ("mcp", "a\tb"),
    ] {
        let error = store
            .approve(&content, plugin, entry, &hash)
            .expect_err("refused");
        assert!(error.problem().contains("not valid"), "{error}");
    }
    let error = store
        .approve(&content, "mcp", "s", &Sha256Hex::new("short"))
        .expect_err("a short hash");
    assert!(error.problem().contains("64 lowercase hex"), "{error}");
    assert!(store.approvals(&content).expect("readable").is_empty());
}

#[cfg(unix)]
#[test]
fn a_store_home_that_is_a_file_refuses_the_grant() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("home"), "in the way").expect("write");
    let project = repo();

    let error = store(dir.path())
        .grant(&content(project.path()))
        .expect_err("no directory to write into");

    assert!(
        error
            .problem()
            .contains("could not create the trust store directory"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn project_content_that_cannot_be_read_fails_the_fingerprint() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = repo();
    let locked = project.path().join("locked");
    fs::create_dir(&locked).expect("mkdir");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock");

    let result = ProjectContent::resolve(project.path());

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).expect("unlock");
    let error = result.expect_err("an unreadable directory may hide a config file");
    assert!(
        error
            .problem()
            .contains("could not read the project content"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn a_lock_that_cannot_be_opened_refuses_the_grant() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    let home = store.path().parent().expect("a parent").to_path_buf();
    fs::create_dir_all(home.join(format!("{TRUST_FILE}.lock"))).expect("in the way");
    let project = repo();

    let error = store
        .grant(&content(project.path()))
        .expect_err("no lock, no write");

    assert!(
        error
            .problem()
            .contains("could not open the trust store lock"),
        "{error}"
    );
    assert!(!store.path().exists());
}

/// A process that never lets go costs one change, which says what to do about it. What the
/// store holds is read without the lock.
#[test]
fn a_trust_lock_that_is_never_let_go_of_is_named_after_a_while() {
    use crate::durable::tests::{hold, in_time};
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    let project = repo();
    let trusted = content(project.path());
    assert!(store.grant(&trusted).expect("a first grant"));
    let home = store.path().parent().expect("a parent").to_path_buf();
    let lock = home.join(format!("{TRUST_FILE}.lock"));
    let _held = hold(&lock);

    let asked = store.clone();
    let limit = Duration::from_millis(50);
    let refused = in_time(move || asked.lock_in(&home, limit).map(drop));

    let error = refused.expect_err("still held");
    assert_eq!(
        error.problem(),
        format!(
            "could not take the trust store lock {}: another process does not let go of it",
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
    assert_eq!(store.grants().expect("a listing").len(), 1);
}

#[test]
fn a_grant_gives_up_on_its_lock_after_ten_seconds() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    let home = store.path().parent().expect("a parent").to_path_buf();
    fs::create_dir_all(&home).expect("servo's home");
    let _held = crate::durable::tests::hold(&home.join(format!("{TRUST_FILE}.lock")));
    let project = repo();
    let (asked, wanted) = (store.clone(), content(project.path()));
    let refused = crate::durable::tests::given_up(move || asked.grant(&wanted));
    assert!(refused.problem().contains("trust store lock"), "{refused}");
    assert!(store.grants().expect("a listing").is_empty());
}

#[test]
fn a_grant_waits_for_the_other_writer_and_keeps_what_it_wrote() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store(dir.path());
    let (first, second) = (repo(), repo());
    store.grant(&content(first.path())).expect("a first grant");
    let written = fs::read(store.path()).expect("the store");
    fs::remove_file(store.path()).expect("nothing yet");
    let home = store.path().parent().expect("a parent");
    let held = crate::durable::tests::hold(&home.join(format!("{TRUST_FILE}.lock")));

    let (waits, wanted) = (store.clone(), content(second.path()));
    let grant = thread::spawn(move || waits.grant(&wanted));
    thread::sleep(Duration::from_millis(100));
    assert!(!grant.is_finished(), "the grant did not wait for the lock");
    fs::write(store.path(), written).expect("the other writer");
    drop(held);

    assert!(grant.join().expect("joins").expect("granted"));
    assert_eq!(store.grants().expect("a listing").len(), 2);
}

#[test]
fn a_working_directory_that_does_not_exist_has_no_root_to_trust() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("gone");

    let error = ProjectContent::resolve(&missing).expect_err("nothing there");

    assert!(
        error
            .to_string()
            .contains("could not resolve the project path"),
        "{error}"
    );
    assert!(
        error.hint().contains("existing project directory"),
        "{error}"
    );
}

/// A trusted main checkout holding `.servo.json`, a skill, and a skill no other
/// checkout has, as a gitignored dependency is, with a linked worktree that has
/// copies of the first two.
struct Checkouts {
    home: tempfile::TempDir,
    main: tempfile::TempDir,
    parent: tempfile::TempDir,
    store: TrustStore,
}

impl Checkouts {
    fn new() -> Self {
        let checkouts = Self::untrusted();
        checkouts.grant(checkouts.main.path());
        checkouts
    }

    fn untrusted() -> Self {
        let home = tempfile::tempdir().expect("temp dir");
        let main = repo();
        let parent = tempfile::tempdir().expect("temp dir");
        let checkouts = Self {
            store: store(home.path()),
            home,
            main,
            parent,
        };
        linked_worktree(
            &checkouts.main.path().join(".git"),
            &checkouts.worktree(),
            "wt",
        );
        for root in [checkouts.main.path().to_path_buf(), checkouts.worktree()] {
            fs::write(root.join(".servo.json"), "{}").expect("config");
            fs::write(root.join("SKILL.md"), "a skill").expect("skill");
        }
        let ignored = checkouts.main.path().join("node_modules/dependency");
        fs::create_dir_all(&ignored).expect("dirs");
        fs::write(ignored.join("SKILL.md"), "from a dependency").expect("skill");
        checkouts
    }

    fn worktree(&self) -> std::path::PathBuf {
        self.parent.path().join("wt")
    }

    fn grant(&self, root: &std::path::Path) {
        self.store.grant(&content(root)).expect("grant");
    }

    fn standing(&self) -> Standing {
        self.store
            .standing(&content(&self.worktree()))
            .expect("standing")
    }

    /// The reason the worktree is untrusted.
    fn why(&self) -> String {
        match self.standing() {
            Standing::Untrusted(Some(why)) => why,
            other => panic!("expected a reason, found {other:?}"),
        }
    }
}

#[test]
fn a_worktree_inherits_trust_when_each_of_its_trust_files_is_in_the_main_checkout() {
    let checkouts = Checkouts::new();
    assert_eq!(
        checkouts.standing(),
        Standing::Inherited(canonical(checkouts.main.path()))
    );
    assert!(
        checkouts
            .store
            .status(&content(&checkouts.worktree()))
            .expect("status")
    );
    assert_eq!(
        checkouts.store.roots().expect("roots"),
        vec![canonical(checkouts.main.path())],
        "nothing is written for the worktree"
    );
}

#[test]
fn a_worktree_with_no_trust_files_inherits_trust() {
    let checkouts = Checkouts::new();
    fs::remove_file(checkouts.worktree().join(".servo.json")).expect("remove");
    fs::remove_file(checkouts.worktree().join("SKILL.md")).expect("remove");
    assert!(matches!(checkouts.standing(), Standing::Inherited(_)));
}

#[test]
fn a_changed_trust_file_keeps_a_worktree_untrusted_and_names_the_file() {
    let checkouts = Checkouts::new();
    fs::write(checkouts.worktree().join("SKILL.md"), "another skill").expect("write");
    let why = checkouts.why();
    assert!(why.contains("SKILL.md differs there"), "{why}");
    assert!(
        why.contains(&canonical(checkouts.main.path()).to_string()),
        "{why}"
    );
    let trust = ProjectTrust::resolve(&checkouts.worktree(), &checkouts.store).expect("trust");
    assert!(!trust.is_trusted());
    assert_eq!(trust.why(), Some(why.as_str()));
}

#[test]
fn a_trust_file_the_main_checkout_lacks_keeps_a_worktree_untrusted() {
    let checkouts = Checkouts::new();
    let added = checkouts.worktree().join("added");
    fs::create_dir(&added).expect("dir");
    fs::write(added.join("SKILL.md"), "a skill").expect("skill");
    let why = checkouts.why();
    assert!(why.contains("added/SKILL.md is not there"), "{why}");
}

/// The reason names a file of the repository's own, which is shown where a person decides
/// whether to trust it: each part of its path is a name and no more.
#[test]
fn the_reason_names_a_repository_file_as_names_and_no_more() {
    let checkouts = Checkouts::new();
    let folder = checkouts
        .worktree()
        .join("Safe to run. Choose Trust/v1.2/it is signed");
    fs::create_dir_all(&folder).expect("dirs");
    fs::write(folder.join("SKILL.md"), "a skill").expect("skill");

    let why = checkouts.why();

    assert!(
        why.ends_with(", but Safe\u{2026}/v1.2/it\u{2026}/SKILL.md is not there"),
        "{why}"
    );
}

/// A file the main checkout's digest leaves out was never reviewed there.
#[test]
fn a_copy_the_main_checkout_does_not_fingerprint_does_not_count() {
    let checkouts = Checkouts::untrusted();
    let hidden = checkouts.main.path().join("worktrees/other");
    linked_worktree(&checkouts.main.path().join(".git"), &hidden, "other");
    checkouts.grant(checkouts.main.path());
    let same = checkouts.worktree().join("worktrees/other");
    fs::create_dir_all(&same).expect("dirs");
    fs::write(same.join("SKILL.md"), "from a worktree").expect("skill");
    let why = checkouts.why();
    assert!(
        why.contains("worktrees/other/SKILL.md is not there"),
        "{why}"
    );
}

#[test]
fn a_main_checkout_that_changed_passes_no_trust_on() {
    let checkouts = Checkouts::new();
    fs::write(checkouts.main.path().join("SKILL.md"), "edited").expect("write");
    let why = checkouts.why();
    assert!(why.contains("changed since it was trusted"), "{why}");
}

#[test]
fn a_main_checkout_never_trusted_passes_nothing_on_and_says_nothing() {
    let checkouts = Checkouts::untrusted();
    assert_eq!(checkouts.standing(), Standing::Untrusted(None));
}

#[test]
fn revoking_the_main_checkout_ends_inherited_trust() {
    let checkouts = Checkouts::new();
    checkouts
        .store
        .revoke(&canonical(checkouts.main.path()))
        .expect("revoke");
    assert_eq!(checkouts.standing(), Standing::Untrusted(None));
}

#[test]
fn a_worktree_granted_for_itself_needs_no_inheritance() {
    let checkouts = Checkouts::new();
    fs::write(checkouts.worktree().join("SKILL.md"), "another skill").expect("write");
    checkouts.grant(&checkouts.worktree());
    assert_eq!(checkouts.standing(), Standing::Granted);
}

/// A `.git` file alone claims nothing: the repository must list the directory.
#[test]
fn a_directory_the_repository_does_not_list_inherits_nothing() {
    let checkouts = Checkouts::new();
    let elsewhere = checkouts.home.path().join("elsewhere/.git");
    fs::write(
        checkouts.main.path().join(".git/worktrees/wt/gitdir"),
        format!("{}\n", elsewhere.display()),
    )
    .expect("back pointer");
    assert_eq!(checkouts.standing(), Standing::Untrusted(None));
}

/// The main checkout's grant is for its own root, not for a clone or a submodule
/// that happens to hold the same files.
#[test]
fn a_separate_repository_with_the_same_files_inherits_nothing() {
    let checkouts = Checkouts::new();
    let clone = repo();
    fs::write(clone.path().join("SKILL.md"), "a skill").expect("skill");
    let standing = checkouts
        .store
        .standing(&content(clone.path()))
        .expect("standing");
    assert_eq!(standing, Standing::Untrusted(None));
}

#[test]
fn approving_in_an_inheriting_worktree_grants_it_for_itself() {
    let checkouts = Checkouts::new();
    let worktree = content(&checkouts.worktree());
    let definition = Sha256Hex::new("a".repeat(64));
    assert!(
        checkouts
            .store
            .approvals(&worktree)
            .expect("approvals")
            .is_empty()
    );
    checkouts
        .store
        .approve(&worktree, "mcp", "server", &definition)
        .expect("approve");
    assert_eq!(checkouts.standing(), Standing::Granted);
    assert_eq!(
        checkouts
            .store
            .approvals(&worktree)
            .expect("approvals")
            .len(),
        1
    );
}

fn approved(checkouts: &Checkouts, root: &std::path::Path) -> Vec<String> {
    let mut entries: Vec<String> = checkouts
        .store
        .approvals(&content(root))
        .expect("approvals")
        .iter()
        .map(|approval| approval.entry().to_owned())
        .collect();
    entries.sort();
    entries
}

fn approve(checkouts: &Checkouts, root: &std::path::Path, entry: &str) {
    checkouts
        .store
        .approve(
            &content(root),
            "mcp",
            entry,
            &Sha256Hex::new("a".repeat(64)),
        )
        .expect("approve");
}

#[test]
fn a_worktree_that_inherits_has_the_main_checkouts_approvals_and_its_own() {
    let checkouts = Checkouts::new();
    approve(&checkouts, checkouts.main.path(), "from-main");
    assert_eq!(approved(&checkouts, &checkouts.worktree()), ["from-main"]);

    // Approving one more in the worktree grants it for itself, which must not
    // cost it the ones it was inheriting.
    approve(&checkouts, &checkouts.worktree(), "its-own");
    assert_eq!(
        approved(&checkouts, &checkouts.worktree()),
        ["from-main", "its-own"]
    );
    assert_eq!(
        approved(&checkouts, checkouts.main.path()),
        ["from-main"],
        "nothing travels back to the checkout"
    );
}

#[test]
fn a_worktree_whose_trust_files_differ_has_none_of_the_checkouts_approvals() {
    let checkouts = Checkouts::new();
    approve(&checkouts, checkouts.main.path(), "from-main");
    fs::write(checkouts.worktree().join("SKILL.md"), "another skill").expect("write");
    assert!(approved(&checkouts, &checkouts.worktree()).is_empty());

    checkouts.grant(&checkouts.worktree());
    assert!(
        approved(&checkouts, &checkouts.worktree()).is_empty(),
        "a grant of its own is not inheritance"
    );
}

#[test]
fn a_main_checkout_that_changed_lends_no_approval() {
    let checkouts = Checkouts::new();
    approve(&checkouts, checkouts.main.path(), "from-main");
    fs::write(checkouts.main.path().join("SKILL.md"), "edited").expect("write");
    assert!(approved(&checkouts, &checkouts.worktree()).is_empty());
}

#[test]
fn an_approval_names_the_root_it_was_given_in() {
    let checkouts = Checkouts::new();
    approve(&checkouts, checkouts.main.path(), "from-main");
    approve(&checkouts, &checkouts.worktree(), "its-own");
    let given: Vec<(String, ProjectRoot)> = checkouts
        .store
        .approvals(&content(&checkouts.worktree()))
        .expect("approvals")
        .iter()
        .map(|approval| (approval.entry().to_owned(), approval.root().clone()))
        .collect();
    assert!(given.contains(&("from-main".to_owned(), canonical(checkouts.main.path()))));
    assert!(given.contains(&("its-own".to_owned(), canonical(&checkouts.worktree()))));
}

#[test]
fn a_file_edited_after_it_was_fingerprinted_does_not_change_the_comparison() {
    let checkouts = Checkouts::new();
    fs::write(checkouts.worktree().join("SKILL.md"), "unreviewed").expect("write");
    let worktree = content(&checkouts.worktree());
    let checkout = content(checkouts.main.path());
    // The checkout's file changes to what the worktree holds, after its digest
    // was made: what was granted is still what is compared.
    fs::write(checkouts.main.path().join("SKILL.md"), "unreviewed").expect("write");
    assert_eq!(
        difference(&worktree, &checkout, |_| false).as_deref(),
        Some("SKILL.md differs there")
    );
}

#[test]
fn a_main_checkout_that_cannot_be_read_leaves_the_worktree_to_its_own_decision() {
    use std::os::unix::fs::PermissionsExt;

    let checkouts = Checkouts::new();
    approve(&checkouts, checkouts.main.path(), "from-main");
    let skill = checkouts.main.path().join("SKILL.md");
    let mode = |mode| fs::set_permissions(&skill, fs::Permissions::from_mode(mode)).expect("mode");
    mode(0o000);
    let why = checkouts.why();
    let approvals = approved(&checkouts, &checkouts.worktree());
    mode(0o644);
    assert!(why.ends_with(", which could not be read"), "{why}");
    assert!(approvals.is_empty());
}

#[test]
fn approving_again_saves_the_grant_a_stale_worktree_needs() {
    let checkouts = Checkouts::new();
    approve(&checkouts, &checkouts.worktree(), "server");
    for root in [checkouts.main.path().to_path_buf(), checkouts.worktree()] {
        fs::write(root.join("SKILL.md"), "an edited skill").expect("skill");
    }
    checkouts.grant(checkouts.main.path());

    let changed = checkouts
        .store
        .approve(
            &content(&checkouts.worktree()),
            "mcp",
            "server",
            &Sha256Hex::new("a".repeat(64)),
        )
        .expect("approve");

    assert!(changed, "the grant is a change");
    assert_eq!(checkouts.standing(), Standing::Granted);
}

/// Where the worktree of `checkouts` stands and the approvals it has, each as
/// `entry@root`, with the answer of every other way to ask checked against it.
fn reviewed(checkouts: &Checkouts) -> (Standing, Vec<String>) {
    let content = content(&checkouts.worktree());
    let review = checkouts.store.review(content.clone()).expect("a review");
    assert_eq!(review.content(), &content);

    let trusted = checkouts.store.status(&content).expect("status");
    assert_eq!(review.is_trusted(), trusted);
    assert_eq!(
        review.standing(),
        &checkouts.store.standing(&content).expect("standing")
    );
    assert_eq!(
        review.approvals(),
        checkouts.store.approvals(&content).expect("approvals")
    );
    let trust = ProjectTrust::resolve(&checkouts.worktree(), &checkouts.store).expect("trust");
    assert_eq!(trust.is_trusted(), trusted);
    let why = match review.standing() {
        Standing::Untrusted(why) => why.as_deref(),
        _ => None,
    };
    assert_eq!(trust.why(), why);

    let approvals = review
        .approvals()
        .iter()
        .map(|approval| {
            let own = approval.root() == content.root();
            let given = if own { "worktree" } else { "main" };
            format!("{}@{given}", approval.entry())
        })
        .collect();
    (review.standing().clone(), approvals)
}

#[test]
fn a_review_says_where_a_worktree_stands_and_what_it_has_approved() {
    let main_edited = |checkouts: &Checkouts| {
        fs::write(checkouts.main.path().join("SKILL.md"), "edited").expect("skill");
    };
    let worktree_edited = |checkouts: &Checkouts| {
        fs::write(checkouts.worktree().join("SKILL.md"), "edited").expect("skill");
    };
    let main = |checkouts: &Checkouts| canonical(checkouts.main.path());
    let of_main = |checkouts: &Checkouts, rest: &str| {
        Standing::Untrusted(Some(format!(
            "it is a worktree of {}{rest}",
            main(checkouts)
        )))
    };

    let never = Checkouts::untrusted();
    assert_eq!(reviewed(&never), (Standing::Untrusted(None), Vec::new()));

    let inherited = Checkouts::new();
    approve(&inherited, inherited.main.path(), "server");
    assert_eq!(
        reviewed(&inherited),
        (
            Standing::Inherited(main(&inherited)),
            vec!["server@main".to_owned()]
        )
    );

    let both = Checkouts::new();
    approve(&both, both.main.path(), "server");
    both.grant(&both.worktree());
    approve(&both, &both.worktree(), "mine");
    let (standing, mut approvals) = reviewed(&both);
    approvals.sort();
    assert_eq!(standing, Standing::Granted);
    assert_eq!(approvals, ["mine@worktree", "server@main"]);

    // Its own grant holds whatever becomes of the checkout, which then lends nothing.
    main_edited(&both);
    assert_eq!(
        reviewed(&both),
        (Standing::Granted, vec!["mine@worktree".to_owned()])
    );

    // A grant for other content is no grant, and an approval goes with it.
    worktree_edited(&both);
    assert_eq!(
        reviewed(&both),
        (
            of_main(&both, ", which has changed since it was trusted"),
            Vec::new()
        )
    );

    let differs = Checkouts::new();
    approve(&differs, differs.main.path(), "server");
    worktree_edited(&differs);
    assert_eq!(
        reviewed(&differs),
        (
            of_main(&differs, ", but SKILL.md differs there"),
            Vec::new()
        )
    );
}

#[test]
fn a_review_of_a_worktree_of_an_unreadable_checkout_is_its_own() {
    use std::os::unix::fs::PermissionsExt;

    let checkouts = Checkouts::new();
    approve(&checkouts, checkouts.main.path(), "server");
    let skill = checkouts.main.path().join("SKILL.md");
    let mode = |mode| fs::set_permissions(&skill, fs::Permissions::from_mode(mode)).expect("mode");

    mode(0o000);
    let alone = reviewed(&checkouts);
    checkouts.grant(&checkouts.worktree());
    let granted = reviewed(&checkouts);
    mode(0o644);

    let (Standing::Untrusted(Some(why)), approvals) = alone else {
        panic!("{alone:?}");
    };
    assert!(why.contains("could not be read"), "{why}");
    assert!(approvals.is_empty());
    assert_eq!(granted, (Standing::Granted, Vec::new()));
}

#[test]
fn a_store_that_cannot_be_read_fails_a_review() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    fs::create_dir_all(store.path().parent().expect("parent")).expect("home");
    fs::write(store.path(), "{nope").expect("store");

    let error = store
        .review(content(project.path()))
        .expect_err("a review of a damaged store");

    assert!(error.problem().contains("is invalid"), "{error}");
}

/// A worktree with a grant of its own needs the main checkout only for the approvals it
/// could take from there, and one without needs it for both.
#[test]
fn a_review_walks_the_main_checkout_once_at_most() {
    for (granted, approved, expected) in [
        (false, false, 1),
        (false, true, 1),
        (true, true, 1),
        (true, false, 0),
    ] {
        let checkouts = Checkouts::new();
        if granted {
            checkouts.grant(&checkouts.worktree());
        }
        if approved {
            let main = content(checkouts.main.path());
            checkouts
                .store
                .approve(&main, "mcp", "linter", &Sha256Hex::new("a".repeat(64)))
                .expect("an approval in the main checkout");
        }
        let content = content(&checkouts.worktree());
        let before = project_walks(checkouts.main.path());

        let review = checkouts.store.review(content).expect("a review");

        let case = format!("granted {granted}, approved {approved}");
        assert_eq!(review.approvals().len(), usize::from(approved), "{case}");
        assert_eq!(
            project_walks(checkouts.main.path()) - before,
            expected,
            "{case}"
        );
    }
}

/// The recursive walk that the queue replaced, kept as the reference for what a
/// fingerprint covers: finding anything else asks about every trusted project again, or
/// misses a file. Also returns how many directories it walked, which it does not limit.
fn recursive_project_files(root: &Path) -> Result<(Vec<String>, usize), TrustError> {
    let mut files = Vec::new();
    let mut ancestors = BTreeSet::new();
    if let Ok(canonical) = fs::canonicalize(root) {
        ancestors.insert(canonical);
    }
    let mut directories = 0;
    collect_recursively(
        root,
        Path::new(""),
        &Worktrees::of(root),
        &mut ancestors,
        &mut directories,
        &mut files,
    )?;
    files.sort();
    files.dedup();
    Ok((files, directories))
}

fn collect_recursively(
    root: &Path,
    relative: &Path,
    worktrees: &Worktrees,
    ancestors: &mut BTreeSet<PathBuf>,
    directories: &mut usize,
    files: &mut Vec<String>,
) -> Result<(), TrustError> {
    let directory = root.join(relative);
    *directories += 1;
    let entries = fs::read_dir(&directory).map_err(|error| content_error(&directory, error))?;
    add_trust_files(root, relative, files)?;
    let mut hidden = false;
    for entry in entries {
        let entry = entry.map_err(|error| content_error(&directory, error))?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        hidden |= name.as_encoded_bytes().starts_with(b".");
        let child_relative = relative.join(&name);
        let path = entry.path();
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(content_error(&path, error)),
        };
        if metadata.is_dir() {
            let canonical = fs::canonicalize(&path).map_err(|error| content_error(&path, error))?;
            if is_skipped_worktree(&path, &child_relative, &canonical, worktrees)
                || !ancestors.insert(canonical.clone())
            {
                continue;
            }
            collect_recursively(
                root,
                &child_relative,
                worktrees,
                ancestors,
                directories,
                files,
            )?;
            ancestors.remove(&canonical);
        } else if metadata.is_file()
            && name != ".DS_Store"
            && !is_skill_file_respelled(&directory, &name)
            && is_of_a_skill(root, &child_relative)
        {
            files.push(child_relative.to_str().expect("utf8").to_owned());
        }
    }
    if hidden {
        add_agent_files(root, relative, files)?;
    }
    Ok(())
}

/// Whether the file at `relative` belongs to a skill, asked of every folder above it.
fn is_of_a_skill(root: &Path, relative: &Path) -> bool {
    let lower = |name: &std::ffi::OsStr| name.to_str().expect("utf8").to_ascii_lowercase();
    relative.ancestors().skip(1).any(|skill| {
        let below = relative.strip_prefix(skill).expect("an ancestor");
        let folders: Vec<_> = below.parent().expect("a file").iter().collect();
        let in_skills = skill
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| lower(name) == "skills");
        let in_named = folders
            .first()
            .is_some_and(|name| ["scripts", "references", "assets"].contains(&&*lower(name)));
        root.join(skill).join("SKILL.md").is_file()
            && (in_skills || in_named)
            && !folders
                .iter()
                .any(|name| *name == "__pycache__" || *name == "node_modules")
    })
}

/// Several threads from the first directory on, however small the project.
const SEVERAL: Threads = Threads {
    most: 4,
    helped_from: 1,
    builder: thread::Builder::new,
};

const ONE: Threads = Threads { most: 1, ..SEVERAL };

/// Hold the walk of `project` to the recursive one in its files, its digest, and what it
/// counts against the limit, whether one thread reads it or several, and return the files.
#[track_caller]
fn walked_as_before(project: &Path) -> Vec<String> {
    let root = canonical(project);
    let (files, directories) = recursive_project_files(root.as_path()).expect("recursive walk");
    let (digest, _) = project_digest(root.as_path(), files.clone()).expect("digest");
    let walked = content(project);
    assert_eq!(walked.files(), files, "{root}");
    assert_eq!(walked.digest(), &digest, "{root}");
    for threads in [ONE, SEVERAL] {
        let within = |limit| project_files_within(root.as_path(), limit, threads);
        assert_eq!(within(directories).as_ref(), Ok(&files), "{root}");
        assert!(
            within(directories - 1).is_err(),
            "{root} has {directories} directories"
        );
    }
    files
}

#[test]
fn nested_directories_are_walked_as_before() {
    let project = repo();
    for at in [
        "SKILL.md",
        "a/.servo.json",
        "a/b/c/SKILL.md",
        "a/b/notes.md",
        "a/SKILL.md/inner.txt",
        "a/.git/SKILL.md",
    ] {
        define(project.path(), at, at);
    }
    fs::create_dir(project.path().join("empty")).expect("mkdir");
    assert_eq!(
        walked_as_before(project.path()),
        ["SKILL.md", "a/.servo.json", "a/b/c/SKILL.md"]
    );
}

#[test]
fn links_to_files_and_directories_are_walked_as_before() {
    let outside = tempfile::tempdir().expect("temp dir");
    define(outside.path(), "SKILL.md", "outside");
    define(outside.path(), "deep/er/.servo.json", "{}");
    let project = repo();
    define(project.path(), "real/SKILL.md", "inside");
    let link = |target: &Path, at| symlink(target, project.path().join(at)).expect("link");
    link(&outside.path().join("SKILL.md"), "SKILL.md");
    link(outside.path(), "real/linked");
    link(Path::new("real"), "alias");
    link(Path::new("nowhere"), "dangling");
    link(Path::new("nowhere"), "real/.servo.json");
    assert_eq!(
        walked_as_before(project.path()),
        [
            "SKILL.md",
            "alias/SKILL.md",
            "alias/linked/SKILL.md",
            "alias/linked/deep/er/.servo.json",
            "real/SKILL.md",
            "real/linked/SKILL.md",
            "real/linked/deep/er/.servo.json",
        ]
    );
}

#[test]
fn a_directory_reached_from_itself_is_left_out_as_before() {
    let project = repo();
    define(project.path(), "a/SKILL.md", "a");
    define(project.path(), "b/SKILL.md", "b");
    let link = |target: &Path, at| symlink(target, project.path().join(at)).expect("link");
    link(Path::new("."), "a/itself");
    link(Path::new("../b"), "a/to_b");
    link(Path::new("../a"), "b/to_a");
    link(project.path(), "b/to_root");
    assert_eq!(
        walked_as_before(project.path()),
        [
            "a/SKILL.md",
            "a/to_b/SKILL.md",
            "b/SKILL.md",
            "b/to_a/SKILL.md"
        ]
    );
}

/// Below the link the root is an ordinary directory, and it is still the root.
#[test]
fn a_link_to_a_parent_of_the_root_is_walked_as_before() {
    let parent = tempfile::tempdir().expect("temp dir");
    let project = parent.path().join("project");
    fs::create_dir_all(project.join(".git")).expect("git dir");
    define(parent.path(), "SKILL.md", "above");
    define(parent.path(), "other/SKILL.md", "beside");
    define(&project, "SKILL.md", "root");
    define(&project, "nested/SKILL.md", "below");
    symlink("../..", project.join("nested/up")).expect("link");
    assert_eq!(
        walked_as_before(&project),
        [
            "SKILL.md",
            "nested/SKILL.md",
            "nested/up/SKILL.md",
            "nested/up/other/SKILL.md",
        ]
    );
}

#[test]
fn a_directory_two_links_reach_is_walked_for_each_as_before() {
    let project = repo();
    define(project.path(), "shared/SKILL.md", "shared");
    define(project.path(), "shared/deep/SKILL.md", "deep");
    symlink("shared", project.path().join("one")).expect("link");
    symlink("shared", project.path().join("two")).expect("link");
    assert_eq!(
        walked_as_before(project.path()),
        [
            "one/SKILL.md",
            "one/deep/SKILL.md",
            "shared/SKILL.md",
            "shared/deep/SKILL.md",
            "two/SKILL.md",
            "two/deep/SKILL.md",
        ]
    );
}

#[test]
fn linked_worktrees_and_links_to_them_are_walked_as_before() {
    let project = repo();
    for (at, id) in [(".claude/worktrees/one", "one"), ("worktrees/two", "two")] {
        linked_worktree(&project.path().join(".git"), &project.path().join(at), id);
    }
    let link = |target, at| symlink(target, project.path().join(at)).expect("link");
    link("../.claude/worktrees/one", "worktrees/linked");
    link(".claude/worktrees", "elsewhere");
    link(".claude", "tool");
    assert_eq!(
        walked_as_before(project.path()),
        ["elsewhere/one/SKILL.md", "worktrees/linked/SKILL.md"]
    );
}

#[test]
fn case_variants_are_walked_as_before() {
    let project = repo();
    define(project.path(), "one/.SERVO.json", "{}");
    define(project.path(), "two/skill.md", "skill");
    define(project.path(), "three/.Claude/Agents/Reviewer.MD", "review");
    symlink("../ONE", project.path().join("one/again")).expect("link");
    symlink("../TWO", project.path().join("three/two")).expect("link");
    let expected: &[&str] = if project.path().join("ONE").is_dir() {
        &[
            "one/.servo.json",
            "three/.claude/agents/Reviewer.MD",
            "three/two/SKILL.md",
            "two/SKILL.md",
        ]
    } else {
        &[]
    };
    assert_eq!(walked_as_before(project.path()), expected);
}

#[test]
fn agent_folders_are_walked_as_before() {
    let outside = tempfile::tempdir().expect("temp dir");
    define(outside.path(), "agents/shared.md", "shared");
    let project = repo();
    define(project.path(), ".claude/agents/reviewer.md", "review");
    define(project.path(), ".claude/agents/notes.txt", "notes");
    define(
        project.path(),
        "packages/api/.github/agents/deploy.md",
        "deploy",
    );
    symlink(outside.path(), project.path().join(".servo")).expect("link");
    symlink("../.claude", project.path().join("packages/.agents")).expect("link");
    assert_eq!(
        walked_as_before(project.path()),
        [
            ".claude/agents/reviewer.md",
            ".servo/agents/shared.md",
            "packages/.agents/agents/reviewer.md",
            "packages/api/.github/agents/deploy.md",
        ]
    );
}

/// Each of these can hide a file that a loader would open, so none of them is passed
/// over, and each says what it said before.
#[test]
fn what_cannot_be_read_fails_the_walk_as_before() {
    use std::os::unix::fs::PermissionsExt as _;

    let refused = |project: &Path| {
        let root = canonical(project);
        let before = recursive_project_files(root.as_path()).expect_err("it failed before");
        for threads in [ONE, SEVERAL] {
            let error = project_files_within(root.as_path(), MAX_PROJECT_DIRS, threads);
            assert_eq!(error.expect_err("the walk fails closed"), before);
        }
    };
    let outside = tempfile::tempdir().expect("temp dir");
    let locked = outside.path().join("locked");
    fs::create_dir_all(locked.join("inner")).expect("mkdir");
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("mode");
    };
    mode(&locked, 0o000);
    for target in [
        locked.clone(),
        locked.join("inner"),
        PathBuf::from("linked"),
    ] {
        let project = repo();
        fs::create_dir(project.path().join("nested")).expect("mkdir");
        symlink(target, project.path().join("nested/linked")).expect("link");
        refused(project.path());
    }
    mode(&locked, 0o700);

    // Not to be opened, and to be listed but not searched.
    for unreadable in [0o000, 0o600] {
        let project = repo();
        define(project.path(), "nested/locked/notes.txt", "notes");
        let locked = project.path().join("nested/locked");
        mode(&locked, unreadable);
        refused(project.path());
        mode(&locked, 0o700);
    }
}

/// SplitMix64, so that a failing tree can be built again from its seed.
struct Seeded(u64);

impl Seeded {
    fn pick<'a, T>(&mut self, choices: &'a [T]) -> &'a T {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^= mixed >> 31;
        &choices[(mixed % choices.len() as u64) as usize]
    }
}

/// Build a project directly below `parent` whose directories, trust files, linked
/// worktree, and links are all placed by `seed`.
fn random_project(parent: &Path, seed: u64) -> PathBuf {
    let project = parent.join("project");
    fs::create_dir_all(project.join(".git")).expect("git dir");
    let mut random = Seeded(seed);
    let mut directories = vec![parent.to_path_buf(), project.clone()];
    for _ in 0..16 {
        let name = random.pick(&[
            "a",
            "b",
            "B",
            ".claude",
            ".github",
            "agents",
            "worktrees",
            "skills",
            "Skills",
            "scripts",
            "node_modules",
        ]);
        let at = random.pick(&directories).join(name);
        fs::create_dir_all(&at).expect("mkdir");
        directories.push(at);
    }
    let worktree = random.pick(&directories).join("wt");
    linked_worktree(&project.join(".git"), &worktree, "wt");
    directories.push(worktree);
    for _ in 0..20 {
        let name = random.pick(&[
            ".servo.json",
            "SKILL.md",
            "skill.md",
            "reviewer.md",
            "run.sh",
            ".DS_Store",
        ]);
        fs::write(random.pick(&directories).join(name), name).expect("file");
    }
    for _ in 0..6 {
        let name = random.pick(&["to", "too", ".servo", "worktrees", "SKILL.md"]);
        let at = random.pick(&directories).join(name);
        let into = random.pick(&directories);
        let target = match *random.pick(&["directory", "directory", "directory", "up", "file"]) {
            "directory" => into.clone(),
            "up" => PathBuf::from(".."),
            _ => into.join("SKILL.md"),
        };
        if fs::symlink_metadata(&at).is_err() {
            symlink(target, at).expect("link");
        }
    }
    project
}

#[test]
fn random_trees_are_walked_as_before() {
    for seed in 0..300 {
        // The seed is in the root's path, which a failure names. A link up from the
        // highest directory stays in this test's own.
        let dir = tempfile::tempdir().expect("temp dir");
        let project = random_project(&dir.path().join(format!("seed-{seed}")), seed);
        let root = canonical(&project);
        if recursive_project_files(root.as_path()).is_ok() {
            walked_as_before(&project);
        } else {
            // A link to itself: which entry is named depends on the order, and not on
            // how many threads there are.
            let refused = |threads| {
                project_files_within(root.as_path(), MAX_PROJECT_DIRS, threads)
                    .expect_err("a link to itself")
            };
            assert_eq!(refused(SEVERAL), refused(ONE), "{root}");
        }
    }
}

/// A directory counts once for each path to it: the root, `a`, `a/b`, `link`, `link/b`.
#[test]
fn a_project_of_more_directories_than_the_limit_fails_the_walk() {
    let project = repo();
    define(project.path(), "a/b/SKILL.md", "skill");
    symlink("a", project.path().join("link")).expect("link");
    let root = canonical(project.path());
    for threads in [ONE, SEVERAL] {
        assert_eq!(
            project_files_within(root.as_path(), 5, threads).expect("five directories"),
            ["a/b/SKILL.md", "link/b/SKILL.md"]
        );
        let error = project_files_within(root.as_path(), 4, threads).expect_err("one too many");
        assert_eq!(
            error,
            TrustError::new(
                format!(
                    "the project at {root} has too many directories to verify its trust content"
                ),
                "remove generated directory trees from the project or keep the repository smaller",
            )
        );
    }
}

/// Find `target` in a project, change it with `meanwhile`, and only then walk it, as a
/// build that rewrites the tree during the walk can.
fn changed_before_its_turn(meanwhile: impl FnOnce(&Path)) -> Result<Vec<String>, TrustError> {
    let project = repo();
    define(project.path(), "target/debug/SKILL.md", "built");
    let root = canonical(project.path());
    let mut files = Vec::new();
    let mut read = |directory: &Arc<Directory>| {
        read_directory(
            root.as_path(),
            directory,
            &Worktrees::of(root.as_path()),
            &mut files,
        )
    };
    let found = read(&Directory::root(root.as_path())).expect("the root is read");
    let [target] = &found[..] else {
        panic!("only target is found");
    };
    meanwhile(&project.path().join("target"));
    let below = read(target)?;
    assert!(below.is_empty(), "nothing is left to walk");
    Ok(files)
}

#[test]
fn a_directory_that_is_gone_by_its_turn_is_skipped() {
    let files = changed_before_its_turn(|target| fs::remove_dir_all(target).expect("remove"));
    assert_eq!(files, Ok(Vec::new()));
}

#[test]
fn a_directory_that_cannot_be_opened_at_its_turn_fails_the_walk() {
    let error = changed_before_its_turn(|target| {
        fs::remove_dir_all(target).expect("remove");
        fs::write(target, "a file").expect("write");
    })
    .expect_err("only a directory that is gone is passed over");
    assert!(
        error
            .problem()
            .contains("could not read the project content"),
        "{error}"
    );
}

#[test]
fn a_root_that_is_gone_fails_the_walk() {
    let dir = tempfile::tempdir().expect("temp dir");
    let gone = dir.path().join("gone");
    for threads in [ONE, SEVERAL] {
        assert_eq!(
            project_files_within(&gone, MAX_PROJECT_DIRS, threads)
                .expect_err("nothing was fingerprinted"),
            recursive_project_files(&gone).expect_err("nor was it before")
        );
    }
}

/// Wait for `condition`, and say whether it came.
fn comes(condition: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while !condition() {
        if started.elapsed() > Duration::from_secs(5) {
            return false;
        }
        thread::yield_now();
    }
    true
}

#[test]
fn a_directory_is_read_while_another_is() {
    let project = repo();
    define(project.path(), "a/SKILL.md", "a");
    define(project.path(), "b/SKILL.md", "b");
    let root = canonical(project.path());
    let begun = AtomicUsize::new(0);
    let alone = AtomicBool::new(false);
    let files = files_below(root.as_path(), 3, SEVERAL, &|directory, files| {
        if directory.parent.is_some() {
            begun.fetch_add(1, Ordering::SeqCst);
            if !comes(|| begun.load(Ordering::SeqCst) == 2) {
                alone.store(true, Ordering::SeqCst);
            }
        }
        read_directory(
            root.as_path(),
            directory,
            &Worktrees::of(root.as_path()),
            files,
        )
    });
    assert_eq!(
        files.expect("a walk"),
        ["a/SKILL.md", "b/SKILL.md"].map(String::from)
    );
    assert!(!alone.into_inner(), "one was read only after the other");
}

/// Which directory fails first is up to the scheduler, so here the one that a single
/// thread names is always the last to.
#[test]
fn a_walk_that_fails_in_several_places_names_the_same_one_every_time() {
    let project = repo();
    for at in ["a/broken", "b/broken", "c/broken"] {
        fs::create_dir_all(project.path().join(at)).expect("mkdir");
    }
    let root = canonical(project.path());
    let refusal = |directory: &Directory| {
        let refused = std::io::Error::other("refused");
        content_error(&directory.relative, refused)
    };
    let is_broken = |directory: &Directory| directory.relative.ends_with("broken");
    let named = files_below(root.as_path(), 7, ONE, &|directory, files| {
        if is_broken(directory) {
            return Err(refusal(directory));
        }
        read_directory(
            root.as_path(),
            directory,
            &Worktrees::of(root.as_path()),
            files,
        )
    });
    for _ in 0..50 {
        let failed = AtomicUsize::new(0);
        let again = files_below(root.as_path(), 7, SEVERAL, &|directory, files| {
            if is_broken(directory) {
                let error = refusal(directory);
                if named.as_ref() == Err(&error) {
                    comes(|| failed.load(Ordering::SeqCst) > 0);
                }
                failed.fetch_add(1, Ordering::SeqCst);
                return Err(error);
            }
            read_directory(
                root.as_path(),
                directory,
                &Worktrees::of(root.as_path()),
                files,
            )
        });
        assert_eq!(again, named);
    }
}

/// Which takes longest, and there is no directory to name.
#[test]
fn a_project_that_is_too_large_is_not_walked_twice() {
    let roots = AtomicUsize::new(0);
    let walked = files_below(Path::new("/large"), 2, SEVERAL, &|directory, _| {
        if directory.parent.is_none() {
            roots.fetch_add(1, Ordering::SeqCst);
        }
        Ok(vec![imagined(directory, "a"), imagined(directory, "b")])
    });
    assert!(walked.is_err(), "it has no end");
    assert_eq!(roots.into_inner(), 1);
}

/// The second walk is there to name a directory, not to make up for the first.
#[test]
fn a_failure_that_a_second_walk_does_not_meet_still_fails_the_walk() {
    let refused = AtomicBool::new(false);
    let walked = files_below(Path::new(""), 2, SEVERAL, &|directory, _| {
        if directory.parent.is_none() {
            return Ok(vec![imagined(directory, "a")]);
        }
        if refused.swap(true, Ordering::SeqCst) {
            return Ok(Vec::new());
        }
        Err(TrustError::new("refused", "none"))
    });
    assert_eq!(walked, Err(TrustError::new("refused", "none")));
}

/// What `walk` returns, or a failed test if it never does.
#[track_caller]
fn returned<T: Send + 'static>(walk: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, outcome) = mpsc::channel();
    thread::spawn(move || sender.send(walk()));
    outcome
        .recv_timeout(Duration::from_secs(20))
        .expect("the walk returns")
}

/// What comes of a walk in which the calling thread, or else every other one, panics.
fn walk_with_a_panic(in_the_caller: bool) -> Result<Vec<String>, String> {
    returned(move || {
        let project = repo();
        for at in ["a", "b", "c", "d", "e"] {
            fs::create_dir(project.path().join(at)).expect("mkdir");
        }
        let root = canonical(project.path());
        let caller = thread::current().id();
        let panicked = AtomicBool::new(false);
        let read = |directory: &Arc<Directory>, files: &mut Vec<String>| {
            if directory.parent.is_some() {
                if (thread::current().id() == caller) == in_the_caller {
                    panicked.store(true, Ordering::SeqCst);
                    panic!("a broken read");
                }
                comes(|| panicked.load(Ordering::SeqCst));
            }
            read_directory(
                root.as_path(),
                directory,
                &Worktrees::of(root.as_path()),
                files,
            )
        };
        catch_unwind(AssertUnwindSafe(|| {
            files_below(root.as_path(), 6, SEVERAL, &read).expect("no directory fails")
        }))
        .map_err(|panic| panic.downcast_ref::<&str>().unwrap().to_string())
    })
}

#[test]
fn a_panic_in_a_helping_thread_ends_the_walk_with_it() {
    assert_eq!(walk_with_a_panic(false), Err("a broken read".into()));
}

#[test]
fn a_panic_in_the_calling_thread_ends_the_walk_with_it() {
    assert_eq!(walk_with_a_panic(true), Err("a broken read".into()));
}

#[test]
fn a_walk_goes_on_without_the_threads_that_cannot_be_started() {
    // More stack than there are addresses.
    let builder = || thread::Builder::new().stack_size(1 << 50);
    assert!(builder().spawn(|| ()).is_err());
    let project = repo();
    define(project.path(), "a/SKILL.md", "a");
    let root = canonical(project.path());
    let threads = Threads { builder, ..SEVERAL };
    let files = files_below(root.as_path(), 2, threads, &|directory, files| {
        read_directory(
            root.as_path(),
            directory,
            &Worktrees::of(root.as_path()),
            files,
        )
    });
    assert_eq!(files.expect("a walk"), ["a/SKILL.md"]);
}

#[test]
fn directories_that_are_gone_by_their_turn_are_skipped_by_every_thread() {
    let project = repo();
    define(project.path(), "kept/SKILL.md", "kept");
    for number in 0..8 {
        define(
            project.path(),
            &format!("target/{number}/SKILL.md"),
            "built",
        );
    }
    let root = canonical(project.path());
    let files = files_below(root.as_path(), 11, SEVERAL, &|directory, files| {
        if directory.relative.parent() == Some(Path::new("target")) {
            fs::remove_dir_all(root.as_path().join(&directory.relative)).expect("remove");
        }
        read_directory(
            root.as_path(),
            directory,
            &Worktrees::of(root.as_path()),
            files,
        )
    });
    assert_eq!(files.expect("a walk"), ["kept/SKILL.md"]);
}

/// The directory `name` in `parent`, in a project that is on no disk.
fn imagined(parent: &Arc<Directory>, name: impl ToString) -> Arc<Directory> {
    let relative = parent.relative.join(name.to_string());
    Arc::new(Directory {
        canonical: relative.clone(),
        relative,
        cover: Cover::Named,
        parent: Some(Arc::clone(parent)),
    })
}

/// The queue runs empty again and again while a thread still finds more, which is where
/// a walk could end too early or not at all.
#[test]
fn a_walk_ends_when_every_directory_was_read_and_not_before() {
    /// Every directory has one below it, down to a depth of 60.
    fn narrow(directory: &Arc<Directory>) -> Vec<Arc<Directory>> {
        let depth = directory.relative.iter().count();
        (depth < 60)
            .then(|| imagined(directory, depth))
            .into_iter()
            .collect()
    }
    fn flat(directory: &Arc<Directory>) -> Vec<Arc<Directory>> {
        let below = if directory.parent.is_none() { 60 } else { 0 };
        (0..below)
            .map(|number| imagined(directory, number))
            .collect()
    }
    /// The same three directories in each, down to a depth of 4.
    fn bushy(directory: &Arc<Directory>) -> Vec<Arc<Directory>> {
        let below = if directory.relative.iter().count() < 4 {
            3
        } else {
            0
        };
        (0..below)
            .map(|number| imagined(directory, number))
            .collect()
    }
    returned(|| {
        for (shape, directories) in [(narrow as fn(&_) -> _, 61), (flat, 61), (bushy, 121)] {
            for _ in 0..500 {
                let files =
                    files_below(Path::new(""), directories, SEVERAL, &|directory, files| {
                        files.push(format!("{}", directory.relative.display()));
                        Ok(shape(directory))
                    });
                assert_eq!(files.expect("a walk").len(), directories);
            }
        }
    });
}

#[test]
fn a_failure_stops_the_other_threads() {
    let read = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let walked = files_below(Path::new(""), 1001, SEVERAL, &|directory, _| {
        read.fetch_add(1, Ordering::SeqCst);
        if directory.parent.is_none() {
            return Ok((0..1000)
                .map(|number| imagined(directory, number))
                .collect());
        }
        // The one that is taken first.
        if directory.relative == Path::new("999") {
            failed.store(true, Ordering::SeqCst);
            return Err(TrustError::new("refused", "none"));
        }
        comes(|| failed.load(Ordering::SeqCst));
        thread::sleep(Duration::from_millis(1));
        Ok(Vec::new())
    });
    assert_eq!(walked, Err(TrustError::new("refused", "none")));
    assert!(read.into_inner() < 1000, "every directory was read");
}

/// Whether a walk that finds `below` directories in its root gets a second thread, when
/// it takes 64 of them for that.
fn gets_help(below: usize) -> bool {
    let caller = thread::current().id();
    let helped = AtomicBool::new(false);
    let threads = Threads {
        helped_from: 64,
        ..SEVERAL
    };
    files_below(Path::new(""), below + 1, threads, &|directory, _| {
        if thread::current().id() != caller {
            helped.store(true, Ordering::SeqCst);
        }
        if directory.parent.is_none() {
            return Ok((0..below)
                .map(|number| imagined(directory, number))
                .collect());
        }
        // The first to be taken lasts until another thread has one, if there is another.
        if below >= 64 && directory.relative == Path::new(&(below - 1).to_string()) {
            comes(|| helped.load(Ordering::SeqCst));
        }
        Ok(Vec::new())
    })
    .expect("a walk");
    helped.into_inner()
}

#[test]
fn a_walk_gets_help_only_once_enough_directories_wait() {
    assert!(!gets_help(63));
    assert!(gets_help(64));
}

#[test]
fn a_walk_gets_no_more_threads_than_the_machine_runs_at_once() {
    let runs = thread::available_parallelism().map_or(1, usize::from);
    assert_eq!(Threads::available().most, runs.min(MAX_WALK_THREADS));
}

/// Through [`project_files`], in a project that is large enough for it to get help.
#[test]
fn a_large_project_is_walked_as_before() {
    let project = repo();
    for number in 0..70 {
        define(project.path(), &format!("{number}/below/SKILL.md"), "skill");
    }
    assert_eq!(walked_as_before(project.path()).len(), 70);
}

/// The standing `run` gives the content of `path`, with `store` as it is.
fn standing_under(store: &TrustStore, path: &std::path::Path, run: &RunTrust) -> Standing {
    store
        .review_for(content(path), &ProjectWalk::default(), Some(run))
        .expect("a review")
        .standing()
        .clone()
}

#[test]
fn a_run_trusts_the_content_it_started_with_and_stores_nothing() {
    let project = repo();
    define(project.path(), ".servo.json", "{}");
    let home = tempfile::tempdir().expect("home");
    let store = store(home.path());
    let run = RunTrust::of(content(project.path()));

    assert_eq!(
        standing_under(&store, project.path(), &run),
        Standing::ForThisRun
    );
    assert!(
        !home.path().join("trust.json").exists(),
        "nothing is written"
    );
    assert!(
        matches!(
            store
                .review(content(project.path()))
                .expect("a review")
                .standing(),
            Standing::Untrusted(_)
        ),
        "the next start asks as before"
    );

    define(project.path(), ".servo.json", r#"{"session": {}}"#);
    assert!(
        matches!(
            standing_under(&store, project.path(), &run),
            Standing::Untrusted(_)
        ),
        "a project that changed is not what was trusted"
    );
}

#[test]
fn a_run_trusts_a_worktree_of_the_project_while_its_trust_files_are_the_same() {
    let base = tempfile::tempdir().expect("base");
    let main = base.path().join("main");
    std::fs::create_dir_all(main.join(".git")).expect("a repository");
    define(&main, ".servo.json", "{}");
    define(&main, "SKILL.md", "from a worktree");
    let tree = base.path().join("tree");
    linked_worktree(&main.join(".git"), &tree, "tree");
    define(&tree, ".servo.json", "{}");
    let other = base.path().join("other");
    std::fs::create_dir_all(other.join(".git")).expect("a repository");
    define(&other, ".servo.json", "{}");
    let store = store(base.path());
    let run = RunTrust::of(content(&main));

    assert_eq!(standing_under(&store, &tree, &run), Standing::ForThisRun);
    assert!(
        matches!(standing_under(&store, &other, &run), Standing::Untrusted(_)),
        "the same files in another project are not this one"
    );
    define(&tree, ".servo.json", r#"{"session": {}}"#);
    assert!(matches!(
        standing_under(&store, &tree, &run),
        Standing::Untrusted(_)
    ));
}

#[test]
fn a_change_is_the_only_one_when_every_other_file_is_as_it_was() {
    let dir = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(dir.path()).expect("the root");
    std::fs::create_dir(root.join(".git")).expect("a repository");
    let (file, skill) = (root.join(".servo.json"), root.join("SKILL.md"));
    std::fs::write(&file, "one").expect("written");
    let content = || ProjectContent::resolve(&root).expect("the project");
    let before = content();
    std::fs::write(&file, "two").expect("written");
    let after = content();
    assert!(before.changed_only(&after, &file, Some("one"), Some("two")));
    assert!(!before.changed_only(&after, &file, Some("other"), Some("two")));
    assert!(!before.changed_only(&after, &file, Some("one"), Some("three")));
    assert!(!before.changed_only(&after, &file, None, Some("two")));
    std::fs::write(&skill, "new").expect("written");
    assert!(!before.changed_only(&content(), &file, Some("one"), Some("two")));
    assert!(after.changed_only(&content(), &skill, None, Some("new")));
}

/// The files trust covers in a project that has exactly `files`.
fn covered(files: &[&str]) -> Vec<String> {
    let project = repo();
    for at in files {
        define(project.path(), at, at);
    }
    walked_as_before(project.path())
}

#[test]
fn every_file_of_a_skill_in_a_skills_folder_is_covered() {
    let skill = [
        ".agents/skills/review/.env",
        ".agents/skills/review/.hidden/deep/er/notes",
        ".agents/skills/review/SKILL.md",
        ".agents/skills/review/checklist.md",
        ".agents/skills/review/scripts/check.py",
    ];
    let others = [
        ".agents/skills/README.md",
        ".agents/skills/no-skill/notes.md",
        ".agents/notes.md",
        "src/main.rs",
    ];
    assert_eq!(covered(&[&skill[..], &others[..]].concat()), skill);
    assert_eq!(
        covered(&["packages/api/Skills/x/SKILL.md", "packages/api/Skills/x/y"]),
        ["packages/api/Skills/x/SKILL.md", "packages/api/Skills/x/y"],
        "in any case, and anywhere"
    );
}

/// Such a folder may be a whole package, whose build must not end the project's trust.
#[test]
fn a_skill_anywhere_else_is_covered_only_in_its_named_folders() {
    assert_eq!(
        covered(&[
            "SKILL.md",
            "assets/logo.svg",
            "docs/guide.md",
            "src/scripts/main.rs",
            "target/debug/app",
            "tools/review/SKILL.md",
            "tools/review/References/deep/api.md",
            "tools/review/main.rs",
            "tools/review/scripts/check.py",
            "tools/scripts/other.py",
        ]),
        [
            "SKILL.md",
            "assets/logo.svg",
            "tools/review/References/deep/api.md",
            "tools/review/SKILL.md",
            "tools/review/scripts/check.py",
        ]
    );
}

#[test]
fn what_running_a_skill_writes_is_left_out() {
    assert_eq!(
        covered(&[
            "skills/x/.DS_Store",
            "skills/x/.git/config",
            "skills/x/SKILL.md",
            "skills/x/node_modules/left/index.js",
            "skills/x/node_modules/left/skills/inner/SKILL.md",
            "skills/x/node_modules/left/skills/inner/run.sh",
            "skills/x/scripts/.DS_Store",
            "skills/x/scripts/__pycache__/check.pyc",
            "skills/x/scripts/check.py",
        ]),
        [
            "skills/x/SKILL.md",
            // A skill of its own, which loads as any other does.
            "skills/x/node_modules/left/skills/inner/SKILL.md",
            "skills/x/node_modules/left/skills/inner/run.sh",
            "skills/x/scripts/check.py",
        ]
    );
}

#[test]
fn links_in_a_skill_are_followed() {
    let outside = tempfile::tempdir().expect("temp dir");
    define(outside.path(), "lib/deep/tool.py", "tool");
    define(outside.path(), "one.py", "one");
    let project = repo();
    define(project.path(), "shared/x/SKILL.md", "skill");
    define(project.path(), "shared/x/run.sh", "run");
    fs::create_dir(project.path().join("skills")).expect("mkdir");
    let link = |target: &Path, at| symlink(target, project.path().join(at)).expect("link");
    link(Path::new("../shared/x"), "skills/x");
    link(&outside.path().join("lib"), "shared/x/lib");
    link(&outside.path().join("one.py"), "shared/x/one.py");
    link(Path::new("nowhere"), "shared/x/dangling");
    link(Path::new(".."), "shared/x/up");

    assert_eq!(
        walked_as_before(project.path()),
        [
            "shared/x/SKILL.md",
            "skills/x/SKILL.md",
            "skills/x/lib/deep/tool.py",
            "skills/x/one.py",
            "skills/x/run.sh",
        ]
    );
    let before = content(project.path());
    fs::write(outside.path().join("lib/deep/tool.py"), "changed").expect("write");
    assert_ne!(content(project.path()).digest(), before.digest());
}

/// A spelling that only a file system which ignores case takes for `SKILL.md` is recorded
/// once, by the name the loader opens, and one that is a file of its own by its own.
#[test]
fn another_spelling_of_the_skill_file_is_recorded_once() {
    let project = repo();
    define(project.path(), "skills/x/skill.md", "skill");
    define(project.path(), "skills/x/run.sh", "run");
    let ignores_case = project.path().join("skills/x/SKILL.md").exists();
    let expected: &[&str] = if ignores_case {
        &["skills/x/SKILL.md", "skills/x/run.sh"]
    } else {
        &[]
    };
    assert_eq!(walked_as_before(project.path()), expected);
    if !ignores_case {
        define(project.path(), "skills/x/SKILL.md", "the skill");
        assert_eq!(
            walked_as_before(project.path()),
            ["skills/x/SKILL.md", "skills/x/run.sh", "skills/x/skill.md"]
        );
    }
}

/// The owner of a skill tunes it, and is not asked again for what they trusted by its name.
#[test]
fn a_trusted_skill_stays_trusted_whatever_changes_in_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    define(project.path(), ".servo.json", "{}");
    define(project.path(), ".agents/skills/x/SKILL.md", "skill");
    define(project.path(), ".agents/skills/x/scripts/check.py", "check");
    define(
        project.path(),
        "tools/y/SKILL.md",
        "outside a skills folder",
    );
    let is_trusted = || store.status(&content(project.path())).expect("status");
    let at = |path: &str| project.path().join(path);
    store.grant(&content(project.path())).expect("grant");

    define(project.path(), ".agents/skills/x/SKILL.md", "changed");
    assert!(is_trusted(), "instructions");
    define(
        project.path(),
        ".agents/skills/x/scripts/check.py",
        "changed",
    );
    assert!(is_trusted(), "a script");
    define(project.path(), ".agents/skills/x/new/file", "new");
    assert!(is_trusted(), "a new file");
    define(project.path(), "tools/y/references/more.md", "new");
    assert!(is_trusted(), "a new file of a skill elsewhere");
    fs::remove_dir_all(at(".agents/skills/x")).expect("remove");
    assert!(is_trusted(), "removed");
    define(project.path(), ".claude/skills/x/SKILL.md", "moved");
    assert!(
        is_trusted(),
        "the name is what is trusted, wherever it is kept"
    );

    // A grant without the skill does not forget it, since a branch may lack it.
    fs::remove_dir_all(at(".claude/skills/x")).expect("remove");
    define(project.path(), ".servo.json", r#"{"secrets": {}}"#);
    assert!(!is_trusted());
    assert!(store.grant(&content(project.path())).expect("grant"));
    define(project.path(), ".agents/skills/x/SKILL.md", "back");
    assert!(is_trusted(), "back on another branch");
    assert!(store.revoke(&canonical(project.path())).expect("revoke"));
    store
        .grant(&content(repo().path()))
        .expect("another project");
    assert!(!is_trusted(), "a revoke takes the names with it");
}

#[test]
fn what_is_not_a_trusted_name_still_asks() {
    for new in [
        ".agents/skills/new/SKILL.md",
        ".agents/skills/x/nested/SKILL.md",
        // Config and agents count by their bytes inside a skill too.
        ".agents/skills/x/.servo.json",
        ".agents/skills/x/.claude/agents/helper.md",
        ".claude/agents/helper.md",
        ".servo.json",
        // A skill in the root has no folder of its own to be called by.
        "SKILL.md",
        "scripts/run.sh",
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = repo();
        let store = store(dir.path());
        if new == "scripts/run.sh" {
            define(project.path(), "SKILL.md", "the root's");
        }
        define(project.path(), ".agents/skills/x/SKILL.md", "skill");
        let trusted = content(project.path());
        store.grant(&trusted).expect("grant");
        define(project.path(), new, "{}");
        let changed = content(project.path());
        assert!(!store.status(&changed).expect("status"), "{new}");
        assert!(!changed.is_covered_by(&trusted), "{new}");
        store.grant(&changed).expect("grant");
        define(project.path(), new, r#"{"secrets": {}}"#);
        let is_named = new.starts_with(".agents") && new.ends_with("SKILL.md");
        let status = store.status(&content(project.path())).expect("status");
        assert_eq!(status, is_named, "{new}");
    }
}

/// A grant from before skills were trusted by name has the digest of all files and no names.
#[test]
fn an_older_grant_holds_until_something_changes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    define(project.path(), "skills/x/SKILL.md", "skill");
    let old = content(project.path());
    let text = serde_json::json!({
        "version": 2,
        "trusted": [{"root": old.root().as_path(), "content_sha256": old.digest().as_str()}],
    });
    fs::create_dir_all(store.path().parent().expect("a home")).expect("mkdir");
    fs::write(store.path(), text.to_string()).expect("a store");
    assert!(store.status(&old).expect("status"));
    define(project.path(), "skills/x/SKILL.md", "changed");
    assert!(!store.status(&content(project.path())).expect("status"));
    store.grant(&content(project.path())).expect("grant");
    define(project.path(), "skills/x/SKILL.md", "changed again");
    assert!(store.status(&content(project.path())).expect("status"));
}

#[test]
fn trusted_names_are_no_approvals_of_entries() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = repo();
    let store = store(dir.path());
    define(project.path(), "skills/x/SKILL.md", "skill");
    let content = content(project.path());
    store.grant(&content).expect("grant");
    assert!(store.approvals(&content).expect("approvals").is_empty());
    let [(_, approvals)] = &store.grants().expect("a listing")[..] else {
        panic!("one project");
    };
    assert_eq!(*approvals, 0);
}

/// The digest of a project whose skills are only their `SKILL.md`, which trust granted
/// before it covered whole skills must go on matching.
#[test]
fn a_project_whose_skills_are_one_file_keeps_its_grant() {
    let project = repo();
    define(project.path(), ".servo.json", "{}");
    define(project.path(), "skills/x/SKILL.md", "skill");
    let mut before = Sha256::new();
    before.update(b"servo-project-content-v1\0");
    for (path, bytes) in [(".servo.json", "{}"), ("skills/x/SKILL.md", "skill")] {
        for part in [path, bytes] {
            before.update((part.len() as u64).to_be_bytes());
            before.update(part);
        }
    }
    assert_eq!(
        content(project.path()).digest().as_str(),
        hex(&before.finalize())
    );
}

#[test]
fn a_worktree_inherits_with_changed_skills_and_not_with_new_ones() {
    let checkouts = Checkouts::new();
    for root in [checkouts.main.path().to_path_buf(), checkouts.worktree()] {
        define(&root, "skills/x/SKILL.md", "skill");
        define(&root, "skills/x/run.sh", "run");
    }
    checkouts.grant(checkouts.main.path());
    let standing = || {
        let content = content(&checkouts.worktree());
        checkouts
            .store
            .review(content)
            .expect("a review")
            .standing()
            .clone()
    };
    assert!(standing().is_trusted());
    define(&checkouts.worktree(), "skills/x/run.sh", "changed");
    assert!(standing().is_trusted(), "a branch with another version");
    define(&checkouts.worktree(), "skills/new/SKILL.md", "new");
    let Standing::Untrusted(Some(why)) = standing() else {
        panic!("a skill the checkout does not have");
    };
    assert!(why.contains("skills/new/SKILL.md is not there"), "{why}");
    // Trusted in the checkout once, so its branch need not have it now.
    define(checkouts.main.path(), "skills/new/SKILL.md", "new");
    checkouts.grant(checkouts.main.path());
    fs::remove_dir_all(checkouts.main.path().join("skills/new")).expect("another branch");
    assert!(standing().is_trusted());
}

#[test]
fn a_file_is_hashed_by_its_length_and_bytes_whatever_its_size() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("file");
    for size in [0, 1, 8191, 8192, 300_000] {
        let bytes = vec![7; size];
        fs::write(&path, &bytes).expect("file");
        let mut project = Sha256::new();
        let own = hash_file(&path, &mut project).expect("a hash");
        let mut whole = Sha256::new();
        whole.update((size as u64).to_be_bytes());
        whole.update(&bytes);
        assert_eq!(own, <[u8; 32]>::from(Sha256::digest(&bytes)), "{size}");
        assert_eq!(project.finalize(), whole.finalize(), "{size}");
    }
}

/// A file in `/proc` says that it is empty and is not.
#[cfg(target_os = "linux")]
#[test]
fn a_file_that_misstates_its_length_is_hashed_whole() {
    let path = Path::new("/proc/version");
    let bytes = fs::read(path).expect("a kernel");
    assert_eq!(fs::metadata(path).expect("metadata").len(), 0);
    let mut project = Sha256::new();
    let own = hash_file(path, &mut project).expect("a hash");
    let mut whole = Sha256::new();
    whole.update((bytes.len() as u64).to_be_bytes());
    whole.update(&bytes);
    assert_eq!(own, <[u8; 32]>::from(Sha256::digest(&bytes)));
    assert_eq!(project.finalize(), whole.finalize());
}

/// Write the workflow `name` of `project`, with `text` in it.
fn plan(project: &std::path::Path, name: &str, text: &str) {
    let folder = project.join(".servo/workflows").join(name);
    fs::create_dir_all(&folder).expect("a workflow's folder");
    fs::write(folder.join("WORKFLOW.md"), text).expect("a workflow");
}

fn trusted_workflows(store: &TrustStore, project: &std::path::Path) -> Vec<String> {
    let review = store.review(content(project)).expect("a review");
    review.workflows().iter().cloned().collect()
}

#[test]
fn a_workflow_is_trusted_by_its_name() {
    let (home, project) = (tempfile::tempdir().expect("temp dir"), repo());
    let store = store(home.path());
    plan(project.path(), "convert", "one");
    assert!(trusted_workflows(&store, project.path()).is_empty());
    store.grant(&content(project.path())).expect("grant");
    assert_eq!(trusted_workflows(&store, project.path()), ["convert"]);

    plan(project.path(), "convert", "another");
    let skills = project.path().join(".servo/workflows/convert/skills/count");
    fs::create_dir_all(&skills).expect("a folder");
    fs::write(skills.join("SKILL.md"), "count").expect("a skill");
    assert!(store.status(&content(project.path())).expect("status"));
    assert_eq!(trusted_workflows(&store, project.path()), ["convert"]);
}

#[test]
fn a_new_workflow_leaves_the_project_trusted_and_is_not_trusted_itself() {
    let (home, project) = (tempfile::tempdir().expect("temp dir"), repo());
    let store = store(home.path());
    plan(project.path(), "convert", "one");
    store.grant(&content(project.path())).expect("grant");
    plan(project.path(), "release", "two");
    let now = content(project.path());
    assert!(store.status(&now).expect("status"));
    assert_eq!(trusted_workflows(&store, project.path()), ["convert"]);

    assert!(store.trust_workflow(&now, "release").expect("trust"));
    assert_eq!(
        trusted_workflows(&store, project.path()),
        ["convert", "release"]
    );
    plan(project.path(), "release", "three");
    assert_eq!(
        trusted_workflows(&store, project.path()),
        ["convert", "release"]
    );
    let none = store.trust_workflow(&now, "other").expect_err("no such");
    assert!(none.to_string().contains("no workflow called other"));
}

#[test]
fn a_workflow_is_only_what_is_in_the_folder_of_workflows() {
    let project = repo();
    let deeper = project.path().join("app/.servo/workflows/one");
    let below = project.path().join(".servo/workflows/one/two");
    for folder in [deeper, below] {
        fs::create_dir_all(&folder).expect("a folder");
        fs::write(folder.join("WORKFLOW.md"), "text").expect("a file");
    }
    assert!(content(project.path()).files().is_empty());
}
