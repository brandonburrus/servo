use super::*;

#[test]
fn scripts_are_those_of_packages_and_of_a_plain_task_file() {
    let home = tempfile::tempdir().expect("a folder");
    let root = home.path();
    let lacks = |line: &str| Scripts::of(root).lacks(line);
    assert!(
        !lacks("npm run lint") && !lacks("task lint"),
        "nothing is known"
    );
    let package = r#"{"scripts": {"test": "x"}}"#;
    std::fs::write(root.join("package.json"), package).expect("a file");
    let taskfile = "version: '3'\ntasks:\n  test: go\n  # no\n  'a:b':\n    cmds:\n      - x\n  docs:check:\n    cmds: [y]\n";
    std::fs::write(root.join("Taskfile.yml"), taskfile).expect("a file");
    for gone in [
        "npm run lint",
        "pnpm run lint -- --fix",
        "task lint",
        "task cmds",
    ] {
        assert!(lacks(gone), "{gone}");
    }
    let there = [
        "npm run test",
        "task test",
        "task a:b",
        "task docs:check",
        "task --list",
        "npm install",
        "task <name>",
    ];
    for there in there {
        assert!(!lacks(there), "{there}");
    }
    let included = format!("includes:\n  x: y\n{taskfile}");
    std::fs::write(root.join("Taskfile.yml"), included).expect("a file");
    assert!(!lacks("task lint"));
}

fn commands(root: &Path, named: &[&str], run: &[CommandHook]) -> Vec<Ready> {
    ready(root, &Scripts::of(root), named.iter().copied(), run)
}

#[test]
fn a_hook_can_run_what_is_named_and_what_the_project_has() {
    let home = tempfile::tempdir().expect("a folder");
    let root = home.path();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("a file");
    assert!(commands(root, &[], &[]).is_empty());
    write("Cargo.toml", "[package]");
    let named = [
        "cargo  doc",
        "docs/guide.md",
        "git push",
        "cargo fmt && ls",
        "no-such-program-here",
        "/compact",
        "cargo run tools/gone.rs",
        "npm run only-in-a-folder",
        "cargo doc",
    ];
    let lines = |run: &[CommandHook]| {
        let found = commands(root, &named, run).into_iter();
        found.map(|one| one.command).collect::<Vec<_>>()
    };
    assert_eq!(lines(&[]), ["cargo doc", "cargo fmt"]);
    let fmt = CommandHook::new("tool_after", "cargo", vec!["fmt".to_owned()]);
    assert_eq!(lines(&[fmt]), ["cargo doc"], "a hook runs it already");
    let many: Vec<String> = (0..99).map(|n| format!("cargo {n:0>100}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(commands(root, &many, &[]).len(), ROOM / 106);
}

#[test]
fn a_script_says_what_it_runs() {
    let home = tempfile::tempdir().expect("a folder");
    let root = home.path();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("a file");
    write(
        "package.json",
        r#"{"scripts": {"format": "prettier --write ."}}"#,
    );
    let format = |runner: &str| {
        vec![(
            format!("{runner} run format"),
            "prettier --write .".to_owned(),
        )]
    };
    assert_eq!(top_scripts(root), format("npm"));
    write("pnpm-lock.yaml", "");
    assert_eq!(top_scripts(root), format("pnpm"));

    let text = "tasks:\n  fmt:\n    # no\n    cmds:\n      - cargo fmt\n    env:\n      API_TOKEN: hunter2\n  'a:b': TOKEN=x go\n  c:\n    internal: true\n";
    let found = tasks(text).expect("plain tasks");
    let says: Vec<(&str, &str)> = found
        .iter()
        .map(|(name, says)| (&**name, &**says))
        .collect();
    assert_eq!(
        says,
        [
            ("a:b", "TOKEN=x go"),
            ("c", "internal: true"),
            ("fmt", "cmds: - cargo fmt env: API_TOKEN: \u{2026}")
        ]
    );
    write("Taskfile.yml", text);
    // What is not on this machine is not offered, so nothing is said of it here.
    if program::find("task", root).is_ok() {
        let found = commands(root, &[], &[]);
        let task = |name: &str| {
            found
                .iter()
                .find(|one| one.command == format!("task {name}"))
        };
        assert_eq!(
            task("fmt").unwrap().runs.as_deref(),
            Some("cmds: - cargo fmt env: API_TOKEN: \u{2026}")
        );
        assert!(!task("a:b").unwrap().runs.as_ref().unwrap().contains('x'));
        assert!(task("c").is_none());
    }
}
