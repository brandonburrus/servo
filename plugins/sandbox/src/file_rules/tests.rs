//! How the rules are read and spelled, on any platform. What the kernel does with
//! them is in `native_tests`.

use std::cell::Cell;

use servo_agent_plugin_sdk::Capabilities;

use super::*;

fn rule(pattern: &str, access: PermissionAccess, verdict: PermissionVerdict) -> FileRule {
    FileRule::new(PathGlob::parse(pattern).expect("a glob"), access, verdict)
}

fn asking(pattern: &str) -> FileRule {
    rule(pattern, PermissionAccess::Write, PermissionVerdict::Ask)
}

fn context(rules: Vec<FileRule>) -> ExecutorContext {
    ExecutorContext::new(
        "/zz-servo/work",
        Some("/zz-servo/home".into()),
        Some("/zz-servo/home/.servo".into()),
        None,
        "/zz-servo/tmp",
    )
    .with_file_rules(rules)
}

fn read(rules: Vec<FileRule>) -> FileRules {
    let context = context(rules);
    FileRules::new(&context, &Layout::from_context(&context)).expect("rules")
}

fn spawn(files: FileAccess) -> SpawnSpec {
    SpawnSpec::new("bash", "/zz-servo/work").with_files(files)
}

#[test]
fn nothing_is_said_without_a_rule_to_hold() {
    let allow = rule("a", PermissionAccess::Write, PermissionVerdict::Allow);
    for rules in [Vec::new(), vec![allow]] {
        let rules = read(rules);
        let folders = ["/zz-servo/other".to_owned()];
        let denies = rules.render(&spawn(FileAccess::default()), &folders, "t");
        assert_eq!(denies.expect("denies"), "");
        rules
            .check(|_| panic!("nothing to check"))
            .expect("no rules");
    }

    let rules = read(vec![asking("a")]);
    let denies = rules.render(&spawn(FileAccess::Unrestricted), &[], "t");
    assert_eq!(denies.expect("denies"), "");
}

#[test]
fn a_rule_that_cannot_be_read_is_named() {
    let problem = |context: &ExecutorContext| {
        let error = FileRules::new(context, &Layout::from_context(context)).expect_err("refused");
        error.message().to_owned()
    };

    let mut homeless = context(vec![asking("ok"), asking("~/keys/*")]);
    homeless.home = None;
    let homeless = problem(&homeless);
    assert!(homeless.contains("the file rule ~/keys/*: "), "{homeless}");

    let long = problem(&context(vec![asking("ok"), asking(&"x".repeat(1025))]));
    assert!(long.contains("the file rule xxxx"), "{long}");
    assert!(long.ends_with("it is longer than any path"), "{long}");
}

#[cfg(unix)]
#[test]
fn a_rule_under_a_folder_that_is_not_text_is_named() {
    use std::os::unix::ffi::OsStrExt as _;
    let mut odd = context(vec![asking("keys/*")]);
    odd.workspace = std::ffi::OsStr::from_bytes(b"/zz-servo/\xff").into();

    let error = FileRules::new(&odd, &Layout::from_context(&odd)).expect_err("refused");

    let said = error.message();
    assert!(said.contains("the file rule keys/*: "), "{said}");
}

#[test]
fn the_rule_the_sandbox_refuses_is_found_among_the_others() {
    let mut globs: Vec<String> = (0..9).map(|n| format!("fine{n}/*")).collect();
    globs[6] = "0bad0/*".to_owned();
    let rules = read(globs.iter().map(|glob| asking(glob)).collect());
    let tries = Cell::new(0);

    let refused = rules.check(|profile| {
        tries.set(tries.get() + 1);
        assert!(profile.starts_with("(version 1)(allow default)\n"));
        let named = profile.contains("0[bB][aA][dD]0") || profile.contains("0bad0");
        named.then(|| "bad".to_owned())
    });

    let said = refused.expect_err("refused").message().to_owned();
    assert_eq!(
        said,
        "the macos sandbox cannot hold the file rule 0bad0/*: bad"
    );
    assert!(tries.get() < 9, "{}", tries.get());
}

#[test]
fn rules_that_are_only_too_many_together_are_counted() {
    let rules = read((0..8).map(|n| asking(&format!("{n}/*"))).collect());

    let refused = rules.check(|profile| {
        let folders = (0..8).filter(|n| profile.contains(&format!("{n}/[^/]*")));
        (folders.count() == 8).then(|| "too long".to_owned())
    });

    let said = refused.expect_err("refused").message().to_owned();
    assert_eq!(
        said,
        "the macos sandbox cannot hold 8 file rules at once: too long"
    );
    rules.check(|_| None).expect("held");
    // Inside another sandbox nothing starts, and no rule is to blame for that.
    rules
        .check(|_| Some("not permitted".to_owned()))
        .expect("not refused");
}

#[test]
fn a_refusal_a_grant_would_not_lift_is_known() {
    let rules = read(vec![
        asking("/zz-opt/data/**/*.db"),
        asking("**/*.pem"),
        asking("db/*"),
    ]);
    let refuses = |operation: &str, target: &str, folders: &[&str]| {
        let folders: Vec<String> = folders.iter().map(|folder| (*folder).to_owned()).collect();
        rules.refuse(&[Denial::new(operation, target)], &folders)
    };

    let create = "file-write-create";
    assert!(refuses(create, "/zz-opt/data/a/1.db", &["/zz-opt/data/a"]));
    assert!(!refuses(
        create,
        "/zz-opt/data/a/1.txt",
        &["/zz-opt/data/a"]
    ));
    // Only a grant takes `**` there.
    assert!(!refuses(create, "/zz-opt/k.pem", &[]));
    assert!(refuses(create, "/zz-opt/k.pem", &["/zz-opt"]));
    // The start of a glob and what is above it may be written in, not moved.
    assert!(!refuses(create, "/zz-opt/data", &["/zz-opt"]));
    assert!(refuses("file-write-unlink", "/zz-opt/data", &["/zz-opt"]));
    assert!(refuses("file-write-unlink", "/zz-opt", &["/"]));
    assert!(!refuses("network-outbound", "db.example.com:443", &[]));
}

#[cfg(unix)]
#[test]
fn a_link_on_the_way_is_pinned_even_when_no_folder_has_to_be() {
    let dir = tempfile::tempdir().expect("a folder");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    for folder in ["work/deep", "tmp"] {
        std::fs::create_dir_all(root.join(folder)).expect("folder");
    }
    std::os::unix::fs::symlink("hop", root.join("way")).expect("link");
    std::os::unix::fs::symlink(&root, root.join("hop")).expect("link");
    // Everything a command can write is under where the links lead.
    let context = ExecutorContext::new(
        root.join("work"),
        Some(root.clone()),
        Some(root.join(".servo")),
        None,
        root.join("tmp"),
    )
    .with_file_rules(vec![asking("~/way/**/*.pem")]);
    let rules = FileRules::new(&context, &Layout::from_context(&context)).expect("rules");
    let refuses = |operation: &str, path: &str| {
        let target = root.join(path).display().to_string();
        rules.refuse(&[Denial::new(operation, target)], &[])
    };

    for link in ["way", "hop"] {
        assert!(refuses("file-write-unlink", link), "{link}");
        assert!(!refuses("file-write-create", link), "{link}");
    }
    assert!(!refuses("file-write-unlink", "work/deep"));
    assert!(refuses("file-write-create", "work/deep/k.pem"));
}

#[test]
fn a_glob_gives_each_level_of_folders_it_goes_through() {
    let below = |glob: &str, contained| -> Vec<String> {
        PathGlob::parse(glob)
            .expect("a glob")
            .folders_below(contained)
            .iter()
            .map(|folder| folder.as_str().to_owned())
            .collect()
    };
    for (glob, contained, expected) in [
        ("db/schema.sql", false, &[][..]),
        ("*.sql", false, &[]),
        ("db/**", false, &[]),
        ("db/**/*.sql", false, &["./db/**"]),
        ("a/*/b/c*/d", false, &["./a/*", "./a/*/b", "./a/*/b/c*"]),
        ("**/keys/*", true, &["**/keys"]),
        ("**/*.pem", true, &[]),
        ("**/*.pem", false, &["**"]),
        ("~/**/keys/**/x", true, &["~/**/keys", "~/**/keys/**"]),
        ("/opt/./*//x", false, &["/opt/*"]),
        ("./**/x", false, &["./**"]),
        ("~", false, &[]),
    ] {
        assert_eq!(below(glob, contained), expected, "{glob}");
    }
}

#[test]
fn a_grant_and_its_rules_are_read_once() {
    let rules = read(vec![asking("**/*.pem")]);
    let grant = Capabilities::new(vec!["/zz-opt".to_owned()], None);
    let spec = spawn(FileAccess::default());

    let first = rules.render(&spec, &grant.write, "t").expect("denies");
    let again = rules.render(&spec, &grant.write, "t").expect("denies");

    assert_eq!(first, again);
    assert_ne!(first, rules.render(&spec, &[], "t").expect("denies"));
    let readings = rules.readings.lock().expect("readings");
    assert_eq!(readings.len(), 2);
}
