use crate::{
    PermissionAnswer, PermissionEntry, PermissionModeSource, PermissionPattern, PermissionReport,
};
use std::path::{Path, PathBuf};

use super::*;

fn words(line: &str) -> Vec<Option<String>> {
    line.split(' ')
        .map(|word| (word != "?").then(|| word.to_owned()))
        .collect()
}

fn glob(text: &str) -> CommandGlob {
    CommandGlob::parse(text).expect("a glob")
}

#[test]
fn a_glob_names_a_command_and_anything_may_follow() {
    for (pattern, line, matches) in [
        ("rm", "rm", true),
        ("rm", "rm -rf x", true),
        ("rm", "rmdir x", false),
        ("git push", "git push origin main", true),
        ("git push", "git pushy", false),
        ("git push", "git", false),
        ("git push", "git -C x push", false),
        ("git * push", "git -C x push --tags", true),
        ("npm*", "npm install", true),
        ("npm*", "npmrc-tool", true),
        ("*", "anything at all", true),
        ("cargo t*t", "cargo test --all", true),
        ("cargo t*t", "cargo build", false),
        ("a*b*c", "axxbxxbxxc", true),
        ("a*b*c", "axxbxx", false),
    ] {
        let line = words(line);
        assert_eq!(glob(pattern).covers(&line), matches, "{pattern}: {line:?}");
        assert_eq!(glob(pattern).touches(&line), matches, "{pattern}: {line:?}");
    }
}

#[test]
fn a_command_name_is_compared_by_its_last_path_part() {
    assert!(glob("git").covers(&words("/usr/bin/git status")));
    assert!(glob("git push").touches(&words("../bin/git push")));
    assert!(!glob("usr").touches(&words("/usr/bin/git")));

    // A glob that writes a path means that path.
    assert!(glob("./build.sh").covers(&words("./build.sh --fast")));
    assert!(!glob("./build.sh").touches(&words("build.sh")));
    assert!(!glob("/usr/bin/git").touches(&words("git status")));
}

#[test]
fn only_the_name_ignores_case_and_only_where_file_names_do() {
    assert_eq!(glob("rm").touches(&words("RM -rf x")), NAMES_IGNORE_CASE);
    assert_eq!(glob("RM").covers(&words("rm x")), NAMES_IGNORE_CASE);
    assert!(!glob("git push").touches(&words("git PUSH")));
}

#[test]
fn an_unknown_word_counts_against_a_command_and_never_for_it() {
    // `git $X` might push, so an entry that asks about a push applies.
    assert!(glob("git push").touches(&words("git ?")));
    assert!(!glob("git push").covers(&words("git ?")));
    // The unknown word can also be nothing, or several words.
    assert!(glob("git push").touches(&words("git ? push")));
    assert!(glob("git push --force").touches(&words("git ?")));
    assert!(glob("git * push").touches(&words("git ? push")));
    // What is known still rules it out.
    assert!(!glob("git push").touches(&words("git status ?")));
    assert!(!glob("git push").touches(&words("cargo ?")));

    // Everything the glob asks for is known, so what follows does not matter.
    assert!(glob("git push").covers(&words("git push ?")));
    assert!(glob("git*").covers(&words("git ?")));
    // `git $X push` is `git push` when `$X` is empty, which this glob is not.
    assert!(!glob("git * push").covers(&words("git ? push")));

    let unnamed = words("? push");
    assert!(glob("git push").touches(&unnamed));
    assert!(!glob("*").covers(&unnamed));
    assert!(!glob("*").touches(&[]));
}

#[test]
fn a_space_inside_a_word_never_helps_a_command() {
    let one_word = [Some("cargo test".to_owned())];
    assert!(!glob("cargo test").covers(&one_word));
    assert!(glob("cargo test").touches(&one_word));

    let quoted = [Some("rm".to_owned()), Some("my file".to_owned())];
    assert!(glob("rm my file").touches(&quoted));
    assert!(!glob("rm my file").covers(&quoted));
    // A word that spells the character standing for a break is not one.
    let forged = [Some("git\u{E000}push".to_owned())];
    assert!(!glob("git push").covers(&forged));
}

#[test]
fn a_command_glob_is_kept_as_one_plain_line() {
    assert_eq!(glob("  git   push ").as_str(), "git push");
    assert_eq!(glob("git push").to_string(), "git push");
    for bad in ["", "   ", "git\npush", "a\u{7}", "a\u{E002}"] {
        assert!(CommandGlob::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_hostile_glob_and_line_are_still_decided_quickly() {
    let pattern = "a*".repeat(200);
    let line = vec![Some("a".repeat(4000)), None, Some("b".repeat(4000))];
    let started = std::time::Instant::now();
    assert!(glob(&pattern).touches(&line));
    assert!(!glob(&format!("{pattern}z")).covers(&line[..1]));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

fn matcher(pattern: &str, checkout: &Path) -> PathMatcher {
    let writable = [PathBuf::from("/scratch")];
    PathGlob::parse(pattern)
        .expect("a glob")
        .resolve(&PathPlaces::new(
            checkout,
            Some(Path::new("/home/me")),
            &writable,
        ))
        .expect("resolves")
}

#[test]
fn a_file_glob_starts_from_the_checkout_home_or_root() {
    let checkout = Path::new("/work/app");
    for (pattern, path, matches) in [
        ("migrations/**", "/work/app/migrations/1.sql", true),
        ("migrations/**", "/work/app/migrations/a/b.sql", true),
        ("migrations/**", "/work/app/migrations", false),
        ("migrations/**", "/work/app/src/migrations/1.sql", false),
        ("migrations/**", "/other/migrations/1.sql", false),
        ("./migrations/**", "/work/app/migrations/1.sql", true),
        ("src/*.rs", "/work/app/src/main.rs", true),
        ("src/*.rs", "/work/app/src/a/main.rs", false),
        ("db/**/*.sql", "/work/app/db/1.sql", true),
        ("db/**/*.sql", "/work/app/db/a/b/1.sql", true),
        ("db/**/*.sql", "/work/app/db/a/b/1.sqlite", false),
        ("~/notes/*", "/home/me/notes/today", true),
        ("~/notes/*", "/work/app/notes/today", false),
        ("/opt/data/**", "/opt/data/x", true),
        // The dot is a dot.
        ("a.b", "/work/app/a.b", true),
        ("a.b", "/work/app/axb", false),
        ("we(ird)[1]", "/work/app/we(ird)[1]", true),
        // With no wildcard at the end, a folder's contents are covered too.
        ("secrets", "/work/app/secrets", true),
        ("secrets", "/work/app/secrets/deep/key", true),
        ("secrets", "/work/app/secrets.txt", false),
        ("src/*", "/work/app/src/a/b", false),
        (".", "/work/app/anything", true),
        ("a", "/work/app/a/line\nbreak", true),
    ] {
        assert_eq!(
            matcher(pattern, checkout).is_match(Path::new(path)),
            matches,
            "{pattern}: {path}"
        );
    }
}

#[test]
fn a_glob_that_starts_anywhere_holds_wherever_a_command_can_write() {
    let pem = matcher("**/*.pem", Path::new("/work/app"));
    assert!(pem.is_match(Path::new("/work/app/key.pem")));
    assert!(pem.is_match(Path::new("/work/app/certs/a/key.pem")));
    assert!(pem.is_match(Path::new("/scratch/moved/key.pem")));
    // The system's certificates are not the project's keys.
    assert!(!pem.is_match(Path::new("/etc/ssl/cert.pem")));
    assert_eq!(pem.sources().len(), pem.starts().len());
}

#[test]
fn the_named_start_of_a_glob_is_what_must_not_move() {
    let starts = |pattern: &str| matcher(pattern, Path::new("/work/app")).starts().to_vec();
    assert_eq!(starts("db/**/*.sql"), [PathBuf::from("/work/app/db")]);
    assert_eq!(
        starts("db/schema.sql"),
        [PathBuf::from("/work/app/db/schema.sql")]
    );
    assert_eq!(starts("*.sql"), [PathBuf::from("/work/app")]);
}

#[test]
fn the_folders_on_the_way_to_a_globs_files_are_named_too() {
    let places = PathPlaces::new(Path::new("/work/app"), None, &[]);
    let named = |glob: &str, contained: bool, path: &str| {
        PathGlob::parse(glob)
            .expect("a glob")
            .folders_below(contained)
            .iter()
            .any(|folder| {
                folder
                    .resolve(&places)
                    .expect("resolves")
                    .is_match(Path::new(path))
            })
    };
    assert!(named("db/**/*.sql", false, "/work/app/db/a/b"));
    assert!(!named("db/**/*.sql", true, "/work/app/db/a/b"));
    assert!(named("**/keys/*", true, "/work/app/x/keys"));
    assert!(!named("**/keys/*", true, "/work/app/x"));
    assert!(!named("migrations/**", false, "/work/app/migrations/a"));
    assert!(!named("a.sql", false, "/work/app/a.sql"));
}

#[test]
fn a_file_glob_ignores_case_only_where_file_names_do() {
    let guarded = matcher("Migrations/**", Path::new("/work/app"));
    assert_eq!(
        guarded.is_match(Path::new("/work/app/migrations/1.sql")),
        NAMES_IGNORE_CASE
    );
}

#[cfg(unix)]
#[test]
fn a_file_glob_follows_a_link_and_keeps_the_name_it_was_written_with() {
    let dir = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    std::fs::create_dir(root.join("real")).expect("real");
    std::os::unix::fs::symlink(root.join("real"), root.join("link")).expect("link");

    let guarded = matcher("link/**", &root);

    assert!(guarded.is_match(&root.join("link/a")));
    assert!(guarded.is_match(&root.join("real/a")));
    assert_eq!(guarded.starts(), [root.join("real"), root.join("link")]);
}

#[test]
fn a_literal_path_has_no_wildcards_and_covers_what_is_under_it() {
    let literal = PathGlob::literal(Path::new("/work/app/a*b"));
    assert_eq!(literal.as_str(), "/work/app/a*b");
    let matcher = literal
        .resolve(&PathPlaces::new(Path::new("/elsewhere"), None, &[]))
        .expect("resolves");
    assert!(matcher.is_match(Path::new("/work/app/a*b")));
    assert!(matcher.is_match(Path::new("/work/app/a*b/c")));
    assert!(!matcher.is_match(Path::new("/work/app/axb")));
}

#[test]
fn a_file_glob_that_cannot_be_held_is_refused() {
    for bad in ["", " ", "a/../b", "~other/x", "a**b", "src/**.rs", "a\nb"] {
        assert!(PathGlob::parse(bad).is_err(), "{bad:?}");
    }
    let home = PathGlob::parse("~/x").expect("a glob");
    assert!(
        home.resolve(&PathPlaces::new(Path::new("/work"), None, &[]))
            .is_err()
    );
}

#[test]
fn a_spawn_holds_every_file_rule_unless_it_is_told_otherwise() {
    assert_eq!(FileAccess::default(), FileAccess::enforced(Vec::new()));
    let rule = FileRule::new(
        PathGlob::parse("a").expect("a glob"),
        PermissionAccess::Write,
        PermissionVerdict::Allow,
    );
    assert_ne!(FileAccess::enforced(vec![rule]), FileAccess::default());
    assert!(matches!(
        PermissionAnswer::deny(None),
        PermissionAnswer::Deny { reason: None, .. }
    ));
    let entry = PermissionEntry::new(
        PermissionPattern::command("rm"),
        PermissionVerdict::Deny,
        None,
    );
    assert_eq!(entry.pattern.pattern, "rm");
    assert_eq!(
        PermissionReport::default().mode_source,
        PermissionModeSource::Default
    );
}

#[test]
fn a_name_folds_as_the_file_system_folds_it() {
    let fold = |name: &str| -> String { name.chars().flat_map(super::folded_case).collect() };
    for (written, same) in [
        ("\u{17f}h", "sh"),
        ("\u{df}h", "ssh"),
        ("\u{1e9e}h", "ssh"),
        ("\u{fb01}nd", "find"),
        ("\u{fb05}at", "stat"),
        ("\u{212a}ill", "kill"),
        ("RM", "rm"),
    ] {
        assert_eq!(fold(written), same, "{written}");
    }
    let glob = CommandGlob::parse("ssh").expect("a glob");
    assert_eq!(
        glob.touches(&[Some("/usr/bin/\u{df}H".to_owned())]),
        NAMES_IGNORE_CASE
    );
}
