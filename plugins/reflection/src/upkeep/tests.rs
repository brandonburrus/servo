use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use servo_agent_plugin_sdk::PastSession;

use super::*;
use crate::kept::now;
use crate::settings::Change;
use crate::slash::ReflectSlash;
use crate::suggest::State;
use crate::testing::{Does as Do, Files, HOUR, Screen, World, lines, settings};

const TOP: &str = "\
# Rules

- Run `scripts/lint.sh` before a commit
- Use npm for scripts
- Keep `docs/guide.md` short, see `origin/main` and `out/app.js`
- Write tests first
";
const WEB: &str = "- Use pnpm for scripts\n- Always write the tests first\n";

fn git_in(root: &Path, args: &[&str]) {
    let who = ["-c", "user.name=a", "-c", "user.email=a@b.c"];
    let mut git = Command::new("git");
    let done = git.args(who).args(args).current_dir(root).output();
    assert!(done.expect("git runs").status.success(), "{args:?}");
}

/// A project where a script was deleted that the instructions still name.
fn tree(root: &Path) {
    let write = |path: &str, text: &str| {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, text).expect("a file");
    };
    write("AGENTS.md", TOP);
    write("web/AGENTS.md", WEB);
    write("scripts/lint.sh", "true");
    write("docs/guide.md", "a guide");
    git_in(root, &["init", "--quiet"]);
    git_in(root, &["add", "."]);
    git_in(root, &["commit", "--quiet", "-m", "one"]);
    git_in(root, &["rm", "--quiet", "scripts/lint.sh"]);
    git_in(root, &["commit", "--quiet", "-m", "two"]);
}

fn world() -> (World, PathBuf) {
    let mut settings = settings();
    settings.changes = vec![Change::Memory, Change::ContextFiles];
    let world = World::with(settings);
    let root = world.reflection.root.clone().expect("a project");
    tree(&root);
    // Too fresh to be read itself, and it says which model works here.
    world.had("ses_now", 60, Vec::new());
    (world, root)
}

fn over(root: &Path) -> (Project, Over) {
    let project = Project {
        root: root.to_path_buf(),
        sources: Arc::new(Files::default()),
    };
    let over = Over::of(&project, None);
    (project, over)
}

fn removes(does: &[Does]) -> Vec<(&str, &Because)> {
    let each = does.iter().map(|does| match does {
        Does::Remove { from, because } => (&*from.line, because),
        other => panic!("{other:?}"),
    });
    each.collect()
}

#[test]
fn code_finds_what_is_gone_and_nothing_that_never_was() {
    let (_world, root) = world();
    let (_, over) = over(&root);
    let gone: Vec<&String> = over.all.iter().flat_map(|told| &told.gone).collect();
    assert_eq!(gone, ["scripts/lint.sh"]);
    let input: Value = serde_json::from_str(&over.input().expect("a question")).unwrap();
    assert_eq!(input["files"][1]["path"], "web/AGENTS.md");
    assert_eq!(input["files"][1]["entries"][0]["id"], 4);
    assert_eq!(input["files"][0]["entries"][0]["under"], "Rules");
    assert_eq!(input["files"][0]["entries"][1].get("gone"), None);
}

#[test]
fn only_what_was_checked_is_taken_out() {
    let (_world, root) = world();
    let (project, over) = over(&root);
    let named = |remove: Value| over.read(&json!({ "remove": remove }).to_string()).unwrap();
    let found = named(json!([
        { "id": 0, "why": "gone", "other": null },
        { "id": 1, "why": "against", "other": 4 },
        { "id": 5, "why": "same", "other": 3 },
        // Nothing of it is gone, there is no such entry, and the other goes itself.
        { "id": 2, "why": "gone", "other": null },
        { "id": 9, "why": "same", "other": 1 },
        { "id": 2, "why": "same", "other": 99 },
        { "id": 4, "why": "against", "other": 1 },
        { "id": 3, "why": "same", "other": 3 },
        { "id": 3, "why": "same", "other": 2 },
    ]));
    let texts: Vec<&str> = removes(&found).into_iter().map(|(text, _)| text).collect();
    let wants = [
        "Run `scripts/lint.sh` before a commit",
        "Use npm for scripts",
        "Always write the tests first",
    ];
    assert_eq!(texts, wants);
    for does in &found {
        let draft = &project.drafts(does).expect("it can be made")[0];
        let lines = |text: &str| text.lines().count();
        assert_eq!(lines(&draft.new) + 1, lines(draft.old.as_deref().unwrap()));
    }
    // It is let be once its reason is gone.
    std::fs::create_dir_all(root.join("scripts")).expect("a folder");
    std::fs::write(root.join("scripts/lint.sh"), "back").expect("a file");
    std::fs::write(root.join("web/AGENTS.md"), "- Nothing\n").expect("a file");
    assert!(found.iter().all(|does| project.drafts(does).is_err()));
    assert!(over.read("no idea").is_none());
}

#[test]
fn two_strategies_can_disagree_and_not_be_doubled() {
    let (_world, root) = world();
    std::fs::write(root.join("CLAUDE.md"), "- Use yarn for scripts\n").expect("a file");
    let (_, over) = over(&root);
    let named = |why: &str| {
        let one = json!({ "remove": [{ "id": 6, "why": why, "other": 4 }] });
        over.read(&one.to_string()).unwrap().len()
    };
    assert_eq!([named("same"), named("against")], [0, 1]);
}

fn against() -> Value {
    json!({ "remove": [{ "id": 1, "why": "against", "other": 4 }] })
}

#[tokio::test]
async fn it_looks_when_they_changed_and_not_twice_in_a_week() {
    let (world, root) = world();
    world.says(&against());
    assert_eq!(world.round().await, None);
    let asked = world.asked();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].input.contains("scripts/lint.sh"));
    let there = world.reflection.suggestions();
    assert_eq!(
        (there.len(), there[0].rank, there[0].state),
        (1, 3, State::Waits)
    );

    std::fs::write(root.join("AGENTS.md"), format!("{TOP}- More\n")).expect("a file");
    world.round().await;
    assert_eq!(world.asked().len(), 1, "it is too soon");
    let kept = &world.reflection.kept;
    let ages = |by: i64| {
        let looked = kept.looked_over("/work/shop").unwrap();
        let at = looked.at - by;
        kept.look_over("/work/shop", Looked { at, ..looked })
            .unwrap();
    };
    ages(WEEK);
    // It was declined, so it is not made again.
    kept.change_suggestions("/work/shop", |there| there[0].state = State::Declined)
        .await
        .unwrap();
    world.says(&against());
    world.round().await;
    assert_eq!(world.asked().len(), 2);
    assert!(kept.looked_over("/work/shop").unwrap().offered.is_empty());
    assert_eq!(world.reflection.suggestions().len(), 1);
    ages(WEEK);
    world.round().await;
    assert_eq!(world.asked().len(), 2, "nothing changed");
}

#[tokio::test]
async fn it_waits_when_it_cannot_look() {
    let (world, _) = world();
    let told = world.round().await.expect("it is told");
    assert!(told.contains("instructions were not looked over"), "{told}");
    world.round().await;
    assert_eq!(world.asked().len(), 1, "it is let be for a while");

    let (world, _) = self::world();
    world.says(&json!("no idea"));
    assert!(world.round().await.is_some());
    let looked = world.reflection.kept.looked_over("/work/shop").unwrap();
    assert!(now() - looked.at < HOUR && looked.read == 0);

    let (world, _) = self::world();
    *world.session.reader.price.lock().unwrap() = Some(2_000_000);
    assert!(world.round().await.unwrap().contains("daily limit"));

    let (world, _) = self::world();
    let only = world.set(settings());
    let none: &[PastSession] = &[];
    let session = world.session.as_ref();
    assert_eq!(only.look_over(session, none).await, Ok(false), "it is off");
    let done = world.reflection.look_over(session, none).await;
    assert_eq!(done, Ok(false), "no model is known");
    assert!(world.asked().is_empty());
}

#[tokio::test]
async fn the_owner_takes_one_out_or_writes_another() {
    use servo_agent_plugin_sdk::SlashCommand as _;
    let (world, root) = world();
    world
        .context
        .is_full
        .store(true, std::sync::atomic::Ordering::SeqCst);
    world.says(&json!({ "remove": [
        { "id": 0, "why": "gone", "other": null },
        { "id": 1, "why": "against", "other": 4 },
    ] }));
    world.round().await;
    let ids: Vec<String> = world
        .reflection
        .suggestions()
        .into_iter()
        .map(|it| it.id)
        .collect();
    let row = |at: usize| -> &'static str { format!("suggestion:{}", ids[at]).leak() };
    let screen = Screen::doing([
        Do::Act("place", row(0)),
        Do::Act("accept", row(0)),
        Do::Act("edit", row(1)),
        Do::Types("Use pnpm everywhere"),
        Do::Act("accept", row(1)),
    ]);
    let slash = ReflectSlash::On(Arc::clone(&world.reflection));
    slash.run("", &screen, world.handle()).await.unwrap();
    let text = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(
        !text.contains("lint.sh") && !text.contains("npm for"),
        "{text}"
    );
    assert!(text.contains("- Use pnpm everywhere\n- Keep"), "{text}");
    let pages = screen.shown.pages.lock().unwrap();
    let first = crate::testing::drawn(&pages[0]);
    assert!(
        first.contains("- Remove: Use npm for scripts: old line"),
        "{first}"
    );
    assert!(
        first.contains("- Project instructions: 2 suggestions"),
        "{first}"
    );
    let read = |row: usize| {
        let servo_agent_plugin_sdk::PageContent::Browser { sheets, .. } = &pages[0].content else {
            panic!("it has rows");
        };
        lines(sheets.read(row, servo_agent_plugin_sdk::Sheet::Details)).join("\n")
    };
    let gone = read(1);
    assert!(gone.contains("-- Run `scripts/lint.sh`"), "{gone}");
    assert!(
        gone.contains("scripts/lint.sh does not exist any more."),
        "{gone}"
    );
    let opposite = read(2);
    assert!(
        opposite.contains("web/AGENTS.md says the opposite:\n\"Use pnpm for scripts\""),
        "{opposite}"
    );
    assert!(opposite.contains("decline"), "{opposite}");
    let looked = read(4);
    assert!(looked.contains("longer than Servo reads"), "{looked}");
}

/// The same project with `task fmt`, whose instructions ask for formatted code.
fn formats(root: &Path) {
    let asks = format!("{TOP}- Make sure that the code is formatted\n");
    std::fs::write(root.join("AGENTS.md"), asks).expect("a file");
    let tasks = "version: '3'\ntasks:\n  fmt: cargo fmt\n  docs: make docs\n";
    std::fs::write(root.join("Taskfile.yml"), tasks).expect("a file");
    std::fs::write(root.join("Cargo.toml"), "[package]\n").expect("a file");
}

#[test]
fn a_hook_is_for_an_entry_and_a_command_that_are_there() {
    let (_world, root) = world();
    formats(&root);
    let project = over(&root).0;
    let over = Over::of(&project, Some(&[]));
    // `task` may not be on this machine, and `cargo` is.
    let at = over.ready.iter().position(|one| one.command == "cargo fmt");
    let at = at.expect("what formats Rust");
    let input: Value = serde_json::from_str(&over.input().expect("a question")).unwrap();
    assert_eq!(input["commands"][at]["command"], "cargo fmt");
    let hooks = |remove: Value, hooks: Value| {
        let answer = json!({ "remove": remove, "hooks": hooks }).to_string();
        let found = over.read(&answer).unwrap();
        let found = found.into_iter().filter_map(|does| match does {
            Does::Hook { from, command } => Some((from.unwrap().line, command)),
            _ => None,
        });
        found.collect::<Vec<_>>()
    };
    let all = json!([
        // One folder only, no such entry, no such command, and then the same command again.
        { "id": 6, "command": at },
        { "id": 99, "command": at },
        { "id": 4, "command": 99 },
        { "id": 4, "command": at },
        { "id": 3, "command": at },
    ]);
    let wants = "Make sure that the code is formatted".to_owned();
    assert_eq!(hooks(json!([]), all), [(wants, "cargo fmt".to_owned())]);
    let goes = json!([{ "id": 4, "why": "against", "other": 1 }]);
    assert!(hooks(goes, json!([{ "id": 4, "command": at }])).is_empty());
    assert_ne!(over.digest, Over::of(&project, None).digest);
}

#[test]
fn one_entry_is_enough_when_a_hook_could_run_something() {
    let (_world, root) = world();
    std::fs::remove_dir_all(root.join("web")).expect("it was there");
    std::fs::write(root.join("AGENTS.md"), "- Format the code\n").expect("a file");
    let project = over(&root).0;
    assert!(Over::of(&project, Some(&[])).input().is_none());
    std::fs::write(root.join("Cargo.toml"), "[package]\n").expect("a file");
    assert!(Over::of(&project, None).input().is_none());
    assert!(Over::of(&project, Some(&[])).input().is_some());
}

#[tokio::test]
async fn a_rule_becomes_a_hook_when_the_owner_wants_it() {
    use servo_agent_plugin_sdk::SlashCommand as _;
    let (world, root) = world();
    formats(&root);
    world.says(&json!({ "remove": [] }));
    world.round().await;
    let asked = &world.asked()[0];
    assert!(!asked.input.contains("commands"), "hooks are off");

    let (world, root) = self::world();
    formats(&root);
    let mut settings = settings();
    settings.changes = vec![Change::ContextFiles, Change::Hooks];
    let own = world.set(settings);
    let project = over(&root).0;
    let run = own.hooks.get().expect("hooks").find_all();
    let over = Over::of(&project, Some(&run));
    let at = over.ready.iter().position(|one| one.command == "cargo fmt");
    world.says(&json!({ "remove": [], "hooks": [{ "id": 4, "command": at }] }));
    let past = world.session.past.list.lock().unwrap().clone();
    let looked = own.look_over(world.session.as_ref(), &past).await;
    assert_eq!(looked, Ok(true));
    let asked = world.asked();
    assert!(asked[0].input.contains("cargo fmt"), "{}", asked[0].input);
    assert!(asked[0].instructions.ends_with(COULD_RUN));
    let there = own.suggestions();
    assert_eq!(there.len(), 1);
    assert_eq!(there[0].says(), "Run cargo fmt at the end of each turn");

    // The entry in other words leads to the same suggestion, with those words.
    let words = |line: &str| {
        let from = Stands {
            path: "AGENTS.md".to_owned(),
            line: line.to_owned(),
        };
        let command = "cargo fmt".to_owned();
        let from = Some(from);
        crate::suggest::of_files(0, Does::Hook { command, from })
    };
    let mut again = there.clone();
    assert_eq!(crate::suggest::put(&mut again, words("Format it")), Ok(()));
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].does.why().unwrap().1, Some("Format it"));
    again[0].state = State::Declined;
    assert!(crate::suggest::put(&mut again, words("Do format")).is_err());

    let row: &'static str = format!("suggestion:{}", there[0].id).leak();
    let screen = Screen::doing([Do::Act("place", row), Do::Act("accept", row)]);
    let slash = ReflectSlash::On(Arc::clone(&own));
    slash.run("", &screen, world.handle()).await.unwrap();
    assert_eq!(own.suggestions()[0].state, State::Accepted);
    let read = {
        let pages = screen.shown.pages.lock().unwrap();
        let servo_agent_plugin_sdk::PageContent::Browser { sheets, .. } = &pages[0].content else {
            panic!("it has rows");
        };
        lines(sheets.read(1, servo_agent_plugin_sdk::Sheet::Details)).join("\n")
    };
    let why = "AGENTS.md says:\n\"Make sure that the code is formatted\"";
    assert!(read.contains(why), "{read}");
    assert!(read.contains("The line stays where it is."), "{read}");

    let mut settings = self::settings();
    settings.changes = vec![Change::Hooks];
    assert!(world.set(settings).suggestions().is_empty());

    // Nobody asks for it any more.
    own.kept
        .change_suggestions("/work/shop", |there| there[0].state = State::Waits)
        .await
        .unwrap();
    std::fs::write(root.join("AGENTS.md"), TOP).expect("a file");
    let screen = Screen::default();
    slash.run("", &screen, world.handle()).await.unwrap();
    let pages = screen.shown.pages.lock().unwrap();
    let drawn = crate::testing::drawn(&pages[0]);
    assert!(!drawn.contains("cargo fmt"), "{drawn}");
}

#[test]
fn a_file_for_a_part_of_the_project_is_known_by_its_path_or_its_front_matter() {
    let with = |field: &str| format!("---\ndescription: x\n{field}\n---\n- Format it\n");
    for whole in ["globs:", "applyTo: '**'", "alwaysApply: true", "paths: []"] {
        assert!(is_for_all(".cursor/rules/a.mdc", &with(whole)), "{whole}");
    }
    for part in [
        "globs: web/**",
        "globs: *.ts",
        "applyTo: 'web/**'",
        "paths:\n  - web/**",
    ] {
        assert!(!is_for_all(".cursor/rules/a.mdc", &with(part)), "{part}");
    }
    assert!(is_for_all("AGENTS.md", "- Format it"));
    assert!(!is_for_all("web/AGENTS.md", "- Format it"));
}
