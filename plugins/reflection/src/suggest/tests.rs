use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::sync::atomic::Ordering;

use super::*;
use crate::config::OfSession;
use crate::settings::Change;
use crate::testing::{HOUR, Screen, World, ran, settings, typed};

fn line(text: &str) -> Does {
    Does::Line {
        line: text.to_owned(),
        folder: None,
        instead_of: None,
    }
}

fn rule(pattern: &str) -> Does {
    Does::Rule {
        pattern: pattern.to_owned(),
        denies: true,
    }
}

/// A project where every kind of change is on, with `agents` in its `AGENTS.md`.
pub(crate) fn world(agents: &str) -> World {
    let mut all = settings();
    all.changes = Change::ALL.to_vec();
    let world = World::with(all);
    fs::write(root(&world).join("AGENTS.md"), agents).unwrap();
    world
}

fn root(world: &World) -> PathBuf {
    world.reflection.root.clone().unwrap()
}

fn agents(world: &World) -> String {
    fs::read_to_string(root(world).join("AGENTS.md")).unwrap()
}

pub(crate) fn maker(world: &World, screen: &Screen) -> Maker {
    Maker {
        root: world.reflection.root.clone(),
        project: world.reflection.project(),
        config: Some(Arc::new(OfSession {
            config: screen.set.clone(),
            session: world.handle(),
        })),
        servers: world.reflection.servers.get(),
    }
}

fn outcome(value: Value, everybody: bool, stops: Option<(&str, bool)>) -> Outcome {
    let mut whole = json!({ "name": "one", "about": "Use pnpm", "did": "made" });
    let fields = value.as_object().unwrap().clone();
    whole.as_object_mut().unwrap().extend(fields);
    let mut outcome: Outcome = serde_json::from_value(whole).unwrap();
    outcome.everybody = everybody;
    outcome.stops = stops.map(|(command, denies)| (command.to_owned(), denies));
    outcome
}

fn said() -> Value {
    json!({ "from": { "said": ["use pnpm"] } })
}

#[test]
fn a_lesson_is_worded_as_a_line() {
    let words = |more: Value| {
        let mut all = said();
        let fields = more.as_object().unwrap().clone();
        all.as_object_mut().unwrap().extend(fields);
        line_of(&outcome(all, true, None))
    };
    assert_eq!(words(json!({})), "Use pnpm");
    assert_eq!(
        words(json!({ "details": "It is\nfaster" })),
        "Use pnpm. It is faster"
    );
    let cut = json!({ "about": "Use pnpm and\u{2026}", "details": "Use pnpm and nothing else" });
    assert_eq!(words(cut), "Use pnpm and nothing else");
    let ran = json!({ "from": { "ran": { "failed": "npm i", "passed": "pnpm i" } } });
    assert_eq!(words(ran), "Run `pnpm i`. `npm i` fails.");
}

#[test]
fn only_a_command_makes_a_rule() {
    let rule = |command: &str| rule_of(&outcome(said(), true, Some((command, true))));
    assert_eq!(rule(" git  push "), Some(super::tests::rule("git push")));
    for odd in ["", "*", "  ", "rm\u{202e}", &"x".repeat(201)] {
        assert_eq!(rule(odd), None, "{odd}");
    }
    assert_eq!(rule_of(&outcome(said(), true, None)), None);
}

#[test]
fn what_is_for_the_owner_or_may_weaken_security_is_no_line() {
    assert!(is_for_everybody(&outcome(said(), true, None)));
    assert!(!is_for_everybody(&outcome(said(), false, None)));
    let weak = json!({
        "from": { "ran": { "failed": "a", "passed": "a -k" } }, "why": "it turns off a check",
    });
    assert!(!is_for_everybody(&outcome(weak, true, None)));
    let change = json!({ "from": { "said": ["x"] }, "was": "Use npm" });
    assert!(!is_for_everybody(&outcome(change, true, None)));
}

#[test]
fn a_wrong_line_is_replaced_where_it_stands() {
    let text = "# A\n  - Use npm\r\nEnd";
    let new = replaced(text, "- Use npm", "Use pnpm");
    assert_eq!(new.as_deref(), Some("# A\n  - Use pnpm\r\nEnd"));
    assert_eq!(replaced(text, "Use yarn", "Use pnpm"), None);
    assert_eq!(replaced(text, "", "Use pnpm"), None);
    assert_eq!(replaced("Use npm\nUse npm", "Use npm", "x"), None);
}

#[test]
fn a_change_is_shown_with_a_few_lines_around_it() {
    let edit = Edit {
        file: PathBuf::from("AGENTS.md"),
        old: Some("1\n2\n3\n4\n5\n6\n".to_owned()),
        new: "1\n2\n3\nfour\n5\n6\n".to_owned(),
    };
    let FileDiff::Hunks { hunks } = diff(&edit) else {
        panic!("it has lines");
    };
    let lines: Vec<&str> = hunks[0].lines.iter().map(|line| &*line.text).collect();
    assert_eq!(
        (hunks[0].before, lines),
        (2, vec!["2", "3", "4", "four", "5", "6"])
    );
}

#[test]
fn the_same_one_is_made_once_and_never_after_a_no() {
    let from = Shown::Said(Vec::new());
    let make = |text: &str| new("one", 0, line(text), &from);
    let mut there = Vec::new();
    assert_eq!(put(&mut there, make("Use pnpm.")), Ok(()));
    assert_eq!(
        put(&mut there, make("use `pnpm`")),
        Err("it is suggested already")
    );
    there[0].state = State::Declined;
    assert_eq!(
        put(&mut there, make("use pnpm")),
        Err("you declined it before")
    );
    let known = with_known(&Memories::default(), &there);
    assert_eq!((known.waiting.len(), known.declined.len()), (0, 1));
    there[0].state = State::Accepted;
    assert_eq!(put(&mut there, make("use pnpm")), Ok(()));
}

#[test]
fn the_strategies_are_said_in_one_line() {
    use servo_agent_plugin_sdk::ContextStrategy;
    let of =
        |name: &str, lines, main| ContextStrategy::new(name, lines, Vec::new()).with_is_main(main);
    let context = ProjectContext::new(vec![of("AGENTS.md", 150, true), of("Cursor", 12, false)])
        .with_generated(vec!["GEMINI.md".to_owned()])
        .with_not_loaded(vec![".cursorrules".to_owned()]);
    assert_eq!(
        in_words(&context).unwrap(),
        "AGENTS.md 150 lines, and Cursor 12 lines, which gets no new rules. GEMINI.md is \
         generated, so it stays as it is. Servo does not read .cursorrules"
    );
    assert_eq!(in_words(&ProjectContext::default()), None);
}

#[tokio::test]
async fn a_line_is_written_only_as_it_was_shown() {
    let (world, screen) = (world("- Be kind\n"), Screen::default());
    let maker = maker(&world, &screen);
    let does = line("Use pnpm");
    let draft = maker.draft(&does).await;
    fs::write(root(&world).join("AGENTS.md"), "- Be quick\n").unwrap();
    assert_eq!(maker.make(&does, &draft).await, Ok(false));
    assert_eq!(agents(&world), "- Be quick\n");

    let draft = maker.draft(&does).await;
    assert_eq!(maker.make(&does, &draft).await, Ok(true));
    assert_eq!(agents(&world), "- Be quick\n- Use pnpm\n");
    assert_eq!(maker.draft(&does).await, Draft::There);
    let wrong = Does::Line {
        line: "Be slow".to_owned(),
        folder: None,
        instead_of: Some(Stands {
            path: "AGENTS.md".to_owned(),
            line: "Be quick".to_owned(),
        }),
    };
    let draft = maker.draft(&wrong).await;
    assert_eq!(maker.make(&wrong, &draft).await, Ok(true));
    assert_eq!(agents(&world), "- Be slow\n- Use pnpm\n");

    world.context.is_full.store(true, Ordering::SeqCst);
    let full = maker.draft(&line("One more")).await;
    assert!(matches!(&full, Draft::Not(why) if why.contains("AGENTS.md is as long")));
    assert_eq!(maker.make(&line("One more"), &full).await, Ok(false));
}

#[tokio::test]
async fn a_rule_goes_through_the_host() {
    let (world, screen) = (world(""), Screen::default());
    let mut maker = maker(&world, &screen);
    let draft = maker.draft(&rule("rm")).await;
    assert_eq!(draft.edits().len(), 1);
    screen.set.refuses.store(true, Ordering::SeqCst);
    let refused = maker.make(&rule("rm"), &draft).await;
    assert!(refused.unwrap_err().contains("the project changed"));
    screen.set.refuses.store(false, Ordering::SeqCst);
    assert_eq!(maker.make(&rule("rm"), &draft).await, Ok(true));
    assert_eq!(maker.draft(&rule("rm")).await, Draft::There);
    maker.config = None;
    assert!(matches!(maker.draft(&rule("rm")).await, Draft::Not(_)));
    maker.project = None;
    assert!(matches!(maker.draft(&line("x")).await, Draft::Not(_)));
}

#[tokio::test]
async fn a_hook_goes_through_the_host_and_has_plain_words() {
    let (world, screen) = (world(""), Screen::default());
    let mut maker = maker(&world, &screen);
    let runs = |command: &str| Does::Hook {
        command: command.to_owned(),
        from: None,
    };
    let draft = maker.draft(&runs("task fmt")).await;
    assert_eq!(draft.edits()[0].new, "turn_end task fmt\n");
    assert_eq!(maker.make(&runs("task fmt"), &draft).await, Ok(true));
    assert_eq!(maker.draft(&runs("task fmt")).await, Draft::There);
    let shell = maker.draft(&runs("task fmt && ls")).await;
    assert!(matches!(shell, Draft::Not(why) if why.contains("No shell")));
    maker.config = None;
    assert!(matches!(maker.draft(&runs("x")).await, Draft::Not(_)));
}

#[tokio::test]
async fn a_command_that_a_hook_runs_already_is_not_suggested() {
    let world = world("- Be kind\n");
    world.had(
        "one",
        5 * HOUR,
        vec![typed(1, "always make the docs"), ran(2, "task docs", true)],
    );
    world.says(&json!({ "lessons": [{
        "kind": "said", "quotes": [{ "n": 1, "text": "always make the docs" }],
        "failed": null, "passed": null, "memory": null,
    }] }));
    world.says(&json!({ "notes": [{
        "id": 0, "keep": true, "name": "docs", "about": "Make the docs", "details": "",
        "all_said": true, "changes": "new", "for": "everybody", "stops": "no", "command": "",
        "always_runs": "task docs",
    }] }));
    assert_eq!(world.round().await, None);
    assert!(world.edits().is_empty() && world.reflection.suggestions().is_empty());
}

#[test]
fn nothing_is_written_outside_the_project_or_through_a_link() {
    let (root, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (root, other) = (root.path(), other.path());
    symlink(other, root.join("web")).unwrap();
    symlink(other.join("x.md"), root.join("AGENTS.md")).unwrap();
    let write = |file: PathBuf| {
        let new = "x".to_owned();
        write_all(
            root,
            &[Edit {
                file,
                old: None,
                new,
            }],
        )
    };
    for bad in ["web/AGENTS.md", "../x.md", "AGENTS.md"] {
        assert!(write(root.join(bad)).is_err(), "{bad}");
    }
    assert!(write(other.join("x.md")).is_err());
    assert!(!other.join("x.md").exists());
    assert!(write(root.join(".github/instructions/a.md")).unwrap());
    let script = root.join("a.md");
    fs::write(&script, "a").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o640)).unwrap();
    let old = Some("a".to_owned());
    let edit = Edit {
        file: script.clone(),
        old,
        new: "b".to_owned(),
    };
    assert!(write_all(root, &[edit]).unwrap());
    let mode = fs::metadata(&script).unwrap().permissions().mode();
    assert_eq!(
        (fs::read_to_string(&script).unwrap(), mode & 0o777),
        ("b".to_owned(), 0o640)
    );
}

/// A session where the owner states a rule, and the answers up to where it goes.
fn teaches(world: &World, note: Value) {
    let words = "always use pnpm here";
    world.had(
        "one",
        5 * HOUR,
        vec![typed(1, words), ran(2, "pnpm i", true)],
    );
    world.says(&json!({ "lessons": [{
        "kind": "said", "quotes": [{ "n": 1, "text": words }],
        "failed": null, "passed": null, "memory": null,
    }] }));
    let mut one = json!({
        "id": 0, "keep": true, "name": "pnpm", "about": "Use pnpm", "details": "",
        "all_said": true, "changes": "new", "for": "everybody", "stops": "no", "command": "",
    });
    let fields = note.as_object().unwrap().clone();
    one.as_object_mut().unwrap().extend(fields);
    world.says(&json!({ "notes": [one] }));
}

fn placed(world: &World, more: Value) {
    let mut place = json!({ "id": 0, "said": false, "folder": null, "instead_of": null });
    let fields = more.as_object().unwrap().clone();
    place.as_object_mut().unwrap().extend(fields);
    world.says(&json!({ "places": [place] }));
}

#[tokio::test]
async fn what_everybody_needs_is_suggested_and_not_saved() {
    let world = world("- Be kind\n");
    teaches(&world, json!({}));
    placed(&world, json!({}));
    assert_eq!(world.round().await, None);
    assert!(world.edits().is_empty());
    let there = world.reflection.suggestions();
    assert_eq!(there.len(), 1);
    assert_eq!((there[0].says(), there[0].rank), ("Use pnpm".to_owned(), 0));
    assert_eq!(agents(&world), "- Be kind\n", "it only waits");
    let asked = world.asked();
    assert!(asked[1].instructions.contains("`for`") && asked[1].instructions.contains("`stops`"));
    assert!(asked[2].input.contains("- Be kind"), "{}", asked[2].input);
    let about = world.reflection.kept.about(&"one".into()).unwrap();
    assert_eq!(about.passes[0].offered[0].id, there[0].id);
}

#[tokio::test]
async fn a_lesson_falls_to_what_can_carry_it() {
    // A file says it already.
    let there = world("- Be kind\n");
    teaches(&there, json!({}));
    placed(&there, json!({ "said": true }));
    there.round().await;
    assert!(there.edits().is_empty() && there.reflection.suggestions().is_empty());

    // No file has room.
    let full = world("- Be kind\n");
    full.context.is_full.store(true, Ordering::SeqCst);
    teaches(&full, json!({}));
    placed(&full, json!({}));
    full.round().await;
    assert_eq!(
        (full.edits().len(), full.reflection.suggestions().len()),
        (1, 0)
    );

    // It is the owner's own.
    let own = world("- Be kind\n");
    teaches(&own, json!({ "for": "user" }));
    own.round().await;
    assert_eq!((own.edits().len(), own.asked().len()), (1, 2));

    // It is to run each time, by a command that the session has.
    for (picks, says) in [
        ("pnpm i", "Run pnpm i at the end of each turn"),
        ("pnpm x", "Use pnpm"),
    ] {
        let always = world("- Be kind\n");
        teaches(&always, json!({ "always_runs": picks }));
        placed(&always, json!({}));
        always.round().await;
        let there = always.reflection.suggestions();
        assert_eq!((there.len(), there[0].says()), (1, says.to_owned()));
        let input: Value = serde_json::from_str(&always.asked()[1].input).unwrap();
        assert_eq!(input["commands_that_passed"], json!(["pnpm i"]));
    }

    // They forbid it.
    let never = world("- Be kind\n");
    teaches(&never, json!({ "stops": "deny", "command": "npm" }));
    never.round().await;
    assert_eq!(never.reflection.suggestions()[0].says(), "Never run npm");
    assert!(never.edits().is_empty());
}

#[tokio::test]
async fn a_kind_that_is_off_is_not_asked_about() {
    let only = |changes: &[Change]| {
        let mut some = settings();
        some.changes = changes.to_vec();
        World::with(some)
    };
    let world = only(&[Change::Memory]);
    teaches(&world, json!({ "stops": "deny", "command": "npm" }));
    world.round().await;
    let system = &world.asked()[1].instructions;
    assert!(
        !system.contains("`for`") && !system.contains("`stops`"),
        "{system}"
    );
    assert_eq!(
        (world.edits().len(), world.reflection.suggestions().len()),
        (1, 0)
    );

    let world = only(&[Change::Permissions]);
    teaches(&world, json!({}));
    world.round().await;
    let about = world.reflection.kept.about(&"one".into()).unwrap();
    assert!(
        world.edits().is_empty(),
        "no memory, and nothing else carries it"
    );
    assert!(about.passes[0].dropped[0].contains("memories are not"));
}

/// Two texts go together, so the first is taken back when the second cannot be written. What
/// somebody else wrote there since stays.
#[test]
fn texts_that_go_together_are_all_written_or_none_is() {
    let folder = tempfile::tempdir().unwrap();
    let (first, new) = (
        folder.path().join("AGENTS.md"),
        folder.path().join("new.md"),
    );
    fs::write(&first, "old\n").unwrap();
    // The file before it is where its folder would be.
    let edit = |file: &Path, old: Option<&str>| Edit {
        file: file.to_owned(),
        old: old.map(str::to_owned),
        new: "changed\n".to_owned(),
    };
    let cannot = edit(&folder.path().join("new.md/below.md"), None);
    let edits = [edit(&first, Some("old\n")), edit(&new, None), cannot];
    assert!(write_all(folder.path(), &edits).is_err());
    assert_eq!(fs::read_to_string(&first).unwrap(), "old\n");
    assert!(!new.exists());

    take_back(&edits[0]);
    assert_eq!(fs::read_to_string(&first).unwrap(), "old\n");
}
