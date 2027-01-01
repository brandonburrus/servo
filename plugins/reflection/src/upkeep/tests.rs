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
    let over = Over::of(&project);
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
