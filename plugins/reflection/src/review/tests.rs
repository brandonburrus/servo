use std::fs;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};

use tokio::io::AsyncWrite;

use super::*;
use crate::slash::tests::offered;
use crate::testing::World;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

fn world() -> (World, Vec<String>) {
    let world = suggest::tests::world("- Be kind\n");
    let ids = offered(&world);
    let short = ids
        .iter()
        .map(|id| id.trim_start_matches("one-").to_owned());
    let short = short.collect();
    (world, short)
}

async fn runs(world: &World, argv: &[&str], input: &str) -> (i32, String) {
    let argv = argv.iter().map(|word| (*word).to_owned()).collect();
    let session: Arc<dyn SessionOps> = world.session.clone();
    let invocation = Invocation::new(argv, world.home.path().into())
        .with_session(session)
        .with_stdin(input.into());
    let (out, err) = (Capture::default(), Capture::default());
    let io = CommandIo::new(out.clone(), err.clone());
    let command = ReflectCommand(Arc::clone(&world.reflection));
    let code = command.invoke(invocation, io).await.unwrap();
    (code, out.text() + &err.text())
}

#[tokio::test]
async fn what_waits_is_shown_with_its_evidence_and_change() {
    let (world, ids) = world();
    let (code, all) = runs(&world, &["show"], "").await;
    let want = format!("{}  Use pnpm\n{}  Ask before git push\n", ids[0], ids[1]);
    assert_eq!((code, all), (0, want));

    let (_, one) = runs(&world, &["show", &ids[0]], "").await;
    let want = format!(
        "{}: a line in the project's instructions\nUse pnpm\n\nIt would change AGENTS.md\n  - Be \
         kind\n+ - Use pnpm\n\nWhat the user said in an earlier session:\n\"use pnpm, \
         [redacted]\"\n",
        ids[0]
    );
    assert_eq!(one, want);
    let (_, rule) = runs(&world, &["show", &ids[1]], "").await;
    assert!(rule.contains(".servo.json\n+ ask git push\n"), "{rule}");
}

#[tokio::test]
async fn a_suggestion_is_reworded_and_stays_the_users_to_decide() {
    let (world, ids) = world();
    let (code, said) = runs(&world, &["revise", &ids[0]], "- Use pnpm in web\n").await;
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("it said: Use pnpm\n"), "{said}");
    runs(&world, &["revise", &ids[0]], "Use pnpm in web and docs").await;
    let one = &world.reflection.suggestions()[0];
    assert_eq!(one.says(), "Use pnpm in web and docs");
    assert_eq!(suggest::says(one.before.as_ref().unwrap()), "Use pnpm");
    assert_eq!(one.state, State::Waits);
    let agents = world.reflection.root.clone().unwrap().join("AGENTS.md");
    assert_eq!(fs::read_to_string(agents).unwrap(), "- Be kind\n");

    // It becomes the other kind, and back.
    let argv = ["revise", &ids[0], "--as", "permissions"];
    assert_eq!(runs(&world, &argv, "deny npm  install").await.0, 0);
    assert_eq!(
        world.reflection.suggestions()[0].says(),
        "Never run npm install"
    );
    let argv = ["revise", "--as", "context_files", &ids[0]];
    assert_eq!(runs(&world, &argv, "Never use npm").await.0, 0);
    let (_, again) = runs(&world, &["revise", &ids[0]], "Never use npm").await;
    assert!(again.contains("says that already"), "{again}");

    let (code, _) = runs(&world, &["note", &ids[0], "only  in the tests"], "").await;
    assert_eq!(code, 0);
    let (_, shown) = runs(&world, &["show", &ids[0]], "").await;
    for part in [
        "reworded in a review it said: Use pnpm\n",
        "does not want it: only in the tests\n",
    ] {
        assert!(shown.contains(part), "{shown}");
    }
}

#[tokio::test]
async fn what_a_new_suggestion_could_not_say_is_refused() {
    let (world, ids) = world();
    let (line, rule) = (ids[0].as_str(), ids[1].as_str());
    let refuses = async |argv: &[&str], input: &str, code: i32, why: &str| {
        let (got, said) = runs(&world, argv, input).await;
        assert_eq!(got, code, "{argv:?}: {said}");
        assert!(said.starts_with("error: ") && said.contains(why), "{said}");
    };
    let long = "a".repeat(LINE + 1);
    for (input, code, why) in [
        ("", 2, "new text"),
        ("one\ntwo", 2, "one line"),
        ("a\u{202e}b", 1, "hidden"),
        (&*long, 1, "601 characters"),
        ("Use hunter2", 1, "secret"),
        ("Run it with sudo", 1, "only the user can write that"),
        ("Be kind", 1, "says it already"),
        ("Ask before git push", 1, "another suggestion"),
    ] {
        refuses(&["revise", line], input, code, why).await;
    }
    refuses(&["revise", rule], "allow git push", 2, "deny <pattern>").await;
    refuses(&["revise", rule], "deny", 2, "start of a command").await;
    refuses(&["revise", line, "--as", "memory"], "x", 2, "`memory`").await;
    refuses(
        &["revise", line, "--as", "hooks"],
        "x",
        2,
        "cannot become a hook",
    )
    .await;
    refuses(&["revise"], "x", 2, "takes an ID").await;
    refuses(&["note", line], "", 2, "why").await;
    refuses(&["note", line, " "], "", 2, "empty").await;
    refuses(&["note", line, "hunter2"], "", 1, "secret").await;
    refuses(&["accept", line], "", 2, "say show, revise, or note").await;
    refuses(&["show", "nope"], "", 1, "no suggestion nope").await;

    *world.session.origin.lock().unwrap() = WorkOrigin::Outside;
    refuses(&["revise", line], "x", 1, "nothing from outside").await;
    refuses(&["note", line, "why"], "", 1, "nothing from outside").await;
    *world.session.origin.lock().unwrap() = WorkOrigin::Owner;

    world.context.is_full.store(true, Ordering::SeqCst);
    refuses(&["revise", line], "Use yarn", 1, "as long as Servo reads").await;
    world.context.is_full.store(false, Ordering::SeqCst);

    let project = &world.reflection.project;
    let kept = &world.reflection.kept;
    kept.change_suggestions(project, |there| there[1].state = State::Declined)
        .await
        .unwrap();
    refuses(&["revise", line], "ask before git push", 1, "declined that").await;
    refuses(&["note", rule, "why"], "", 1, "decided on it already").await;
    assert_eq!(world.reflection.suggestions()[0].before, None);
    kept.change_suggestions(project, |there| there[0].state = State::Accepted)
        .await
        .unwrap();
    assert!(
        runs(&world, &["show"], "")
            .await
            .1
            .contains("nothing waits")
    );
}

/// What the user changed since the model looked is not overwritten.
#[tokio::test]
async fn a_workflow_is_rewritten_whole_and_runs_nothing_new() {
    const TEXT: &str = "---\nname: tidy-up\ndescription: Tidy\n---\n\n# Tidy\n- run: npm test\n";
    let (world, ids) = world();
    let sources = world.reflection.workflows.get().unwrap();
    let flow = by_hand::checked(sources.as_ref(), TEXT, None).unwrap();
    let of_line = ids[0].clone();
    world
        .reflection
        .kept
        .change_suggestions("/work/shop", |there| there[1].does = Does::Workflow(flow))
        .await
        .unwrap();
    let mut settings = world.reflection.settings.clone();
    settings.changes = Change::ALL.to_vec();
    let mut world = world;
    world.reflection = world.set(settings);
    let id = &*ids[1];
    let (_, shown) = runs(&world, &["show", id], "").await;
    assert!(shown.contains("a new workflow for the project"), "{shown}");
    assert!(shown.contains(".servo/workflows/tidy-up/WORKFLOW.md\n+ ---\n+ name"));

    // It keeps the limit that new ones get, whatever the text says.
    let endless = TEXT.replace("---\n\n#", "limits:\n  requests: 90000\n---\n\n#");
    let longer = format!("{endless}# Report");
    let (code, said) = runs(&world, &["revise", id], &longer).await;
    assert_eq!(code, 0, "{said}");
    assert!(
        said.contains("it said: tidy-up, with the steps Tidy\n"),
        "{said}"
    );
    let (_, shown) = runs(&world, &["show", id], "").await;
    assert!(
        shown.contains("it said: tidy-up, with the steps Tidy\n"),
        "{shown}"
    );
    assert!(shown.contains("limits: { requests: 20 }"), "{shown}");
    assert!(!shown.contains("90000"), "{shown}");
    for (text, why) in [
        ("", "has to hold the new text"),
        ("no steps", "it does not start with front matter"),
        (
            &*format!("{TEXT}- run: rm -r out"),
            "a command that the suggestion does not have",
        ),
        (&*format!("{TEXT}hunter2"), "a secret"),
    ] {
        let (code, said) = runs(&world, &["revise", id], text).await;
        assert!(code != 0 && said.contains(why), "{said}");
    }
    let argv = ["revise", &*of_line, "--as", "workflows"];
    let (code, said) = runs(&world, &argv, TEXT).await;
    assert_eq!(code, 1);
    assert!(said.contains("only a suggested workflow"), "{said}");
}

#[tokio::test]
async fn an_agent_definition_is_rewritten_and_gets_no_more_rights() {
    let (mut world, ids) = world();
    let sources = world.reflection.agents.get().unwrap();
    let root = world.reflection.root.clone().unwrap();
    let text = "---\nname: races\ndescription: Looks for races\nread_only: true\n---\nLook.\n";
    let new = root.join(".servo/agents/races.md");
    let new = helpers::checked(sources.as_ref(), &root, &new, text, None).unwrap();
    let old = crate::testing::TIDIER.to_owned();
    let file = root.join(".servo/agents/tidier.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, &old).unwrap();
    let changed = old.replace("Tidies", "Tidies up");
    let change =
        helpers::checked(sources.as_ref(), &root, &file, &changed, Some(old.clone())).unwrap();
    let kept = &world.reflection.kept;
    kept.change_suggestions("/work/shop", |there| {
        there[0].does = Does::Agent(new);
        there[1].does = Does::Agent(change);
    })
    .await
    .unwrap();
    let mut settings = world.reflection.settings.clone();
    settings.changes = Change::ALL.to_vec();
    world.reflection = world.set(settings);

    let (_, shown) = runs(&world, &["show", &ids[0]], "").await;
    assert!(
        shown.contains("a new agent definition for the project"),
        "{shown}"
    );
    assert!(
        shown.contains(".servo/agents/races.md\n+ ---\n+ name: races"),
        "{shown}"
    );
    let (_, shown) = runs(&world, &["show", &ids[1]], "").await;
    assert!(shown.contains("a change to an agent definition"), "{shown}");

    // A new one can have another name, and then has another file.
    let other = text.replace("name: races", "name: race-finder");
    let (code, said) = runs(&world, &["revise", &ids[0]], &other).await;
    assert_eq!(code, 0, "{said}");
    let (_, shown) = runs(&world, &["show", &ids[0]], "").await;
    assert!(shown.contains(".servo/agents/race-finder.md"), "{shown}");
    let shorter = old.replace("Tidy up.", "Tidy.");
    assert_eq!(runs(&world, &["revise", &ids[1]], &shorter).await.0, 0);
    for (id, text, why) in [
        (&ids[0], String::new(), "has to hold the new text"),
        (&ids[0], "no".to_owned(), "it is no definition"),
        (&ids[0], format!("{text}hunter2"), "a secret"),
        (
            &ids[0],
            text.replace("read_only", "model: big\nread_only"),
            "its other fields",
        ),
        (
            &ids[1],
            old.replace("name: tidier", "name: other"),
            "has to stay tidier",
        ),
        (&ids[1], old.replace("true", "false"), "let it change files"),
    ] {
        let (code, said) = runs(&world, &["revise", id], &text).await;
        assert!(code != 0 && said.contains(why), "{why}: {said}");
    }
    let (code, _) = runs(
        &world,
        &["revise", &ids[0], "--as", "context_files"],
        "Look",
    )
    .await;
    assert_eq!(code, 0);
    let (_, said) = runs(&world, &["revise", &ids[0], "--as", "agents"], text).await;
    assert!(said.contains("only a suggested agent definition"), "{said}");
}

#[tokio::test]
async fn a_skill_is_rewritten_and_keeps_its_other_fields() {
    let (mut world, ids) = world();
    let sources = world.reflection.skills.get().unwrap();
    let root = world.reflection.root.clone().unwrap();
    let text = "---\nname: add-field\ndescription: Adds a field\n---\nRun it.\n";
    let new = root.join(".servo/skills/add-field/SKILL.md");
    let new = jobs::checked(sources.as_ref(), &root, &new, text, None).unwrap();
    let old = crate::testing::RELEASE.to_owned();
    let file = root.join(".servo/skills/release/SKILL.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, &old).unwrap();
    let changed = old.replace("Ships", "Ships it");
    let change = jobs::checked(sources.as_ref(), &root, &file, &changed, Some(old.clone()));
    let kept = &world.reflection.kept;
    kept.change_suggestions("/work/shop", |there| {
        there[0].does = Does::Skill(new);
        there[1].does = Does::Skill(change.unwrap());
    })
    .await
    .unwrap();
    let mut settings = world.reflection.settings.clone();
    settings.changes = Change::ALL.to_vec();
    world.reflection = world.set(settings);

    let (_, shown) = runs(&world, &["show", &ids[0]], "").await;
    for says in ["a new skill", ".servo/skills/add-field/SKILL.md\n+ ---"] {
        assert!(shown.contains(says), "{shown}");
    }
    let (_, shown) = runs(&world, &["show", &ids[1]], "").await;
    assert!(shown.contains("a change to a skill"), "{shown}");

    // A new one can have another name, and then has another folder.
    let other = text.replace("add-field", "new-field");
    let (code, said) = runs(&world, &["revise", &ids[0]], &other).await;
    assert_eq!(code, 0, "{said}");
    let (_, shown) = runs(&world, &["show", &ids[0]], "").await;
    assert!(
        shown.contains(".servo/skills/new-field/SKILL.md"),
        "{shown}"
    );
    let shorter = old.replace("Tag it.", "Tag.");
    assert_eq!(runs(&world, &["revise", &ids[1]], &shorter).await.0, 0);
    for (id, text, why) in [
        (&ids[0], String::new(), "has to hold the new text"),
        (&ids[0], "no".to_owned(), "it is no skill"),
        (&ids[0], format!("{text}hunter2"), "a secret"),
        (
            &ids[0],
            format!("{text}npm i --force"),
            "may turn off a check",
        ),
        (&ids[1], text.to_owned(), "its other fields"),
        (
            &ids[1],
            old.replace("release", "ship"),
            "has to stay release",
        ),
    ] {
        let (code, said) = runs(&world, &["revise", id], &text).await;
        assert!(code != 0 && said.contains(why), "{why}: {said}");
    }
    let as_line = ["revise", &ids[0], "--as", "context_files"];
    assert_eq!(runs(&world, &as_line, "Look").await.0, 0);
    let (_, said) = runs(&world, &["revise", &ids[0], "--as", "skills"], text).await;
    assert!(said.contains("only a suggested skill"), "{said}");
}

#[tokio::test]
async fn a_change_at_the_same_time_wins() {
    let (world, _) = world();
    let call = Call {
        reflection: Arc::clone(&world.reflection),
        session: world.session.clone(),
        stdin: Vec::new(),
    };
    let seen = world.reflection.suggestions()[0].clone();
    let project = &world.reflection.project;
    let edits = |there: &mut Vec<Suggestion>| {
        there[0].does = suggest::rule("npm", true).unwrap();
    };
    world
        .reflection
        .kept
        .change_suggestions(project, edits)
        .await
        .unwrap();
    let changed = tokio::task::spawn_blocking(move || call.change(&seen, |_, _| Ok(())));
    let refusal = changed.await.unwrap().unwrap_err();
    assert!(refusal.text.contains("at the same time"));
}

#[tokio::test]
async fn the_model_is_told_once_which_one_is_in_front_of_the_user() {
    let (world, ids) = world();
    let hook = Tells(Arc::clone(&world.reflection));
    let hears = async |input: UserMessageInput| {
        let answer = UserMessageHook::call(&hook, input, &world.ctx()).await;
        match answer.unwrap() {
            UserMessageAnswer::Continue { patch } => patch,
            other => panic!("{other:?}"),
        }
    };
    let says = || UserMessageInput::new("is it so everywhere?");
    assert!(hears(says()).await.is_none(), "it is no review");

    let session = SessionId::from("ses_now");
    fs::create_dir_all(world.home.path().join("sessions/ses_now")).unwrap();
    let about = About {
        suggestion: format!("one-{}", ids[0]),
        told: false,
    };
    world.reflection.kept.set_review(&session, &about).unwrap();
    let mut outside = says();
    outside.from = Some("an issue".to_owned());
    assert!(hears(outside).await.is_none());
    // A message that is refused after the hook has told nothing.
    assert!(hears(says()).await.is_some());
    let patch = hears(says()).await.unwrap();
    patch.was_told();
    assert_eq!(
        (patch.input.as_str(), patch.quiet),
        ("is it so everywhere?", true)
    );
    let note = patch.note.unwrap();
    assert!(
        note.contains(&format!("reflect revise {}", ids[0])),
        "{note}"
    );
    assert!(patch.context.unwrap().contains("+ - Use pnpm"));
    assert!(hears(says()).await.is_none(), "it knows");
}

#[tokio::test]
async fn a_review_is_not_read_afterwards() {
    let (world, _) = world();
    let review = world
        .reflection
        .kept
        .suggestions(&world.reflection.project)
        .unwrap();
    assert_eq!(review.len(), 2);
    {
        let mut list = world.session.past.list.lock().unwrap();
        let past = list.remove(0).with_purpose(Some(PURPOSE.to_owned()));
        list.push(past);
    }
    assert_eq!(world.round().await, None);
    assert!(world.session.past.read.lock().unwrap().is_empty());
}

#[test]
fn only_a_review_has_the_command() {
    let world = World::new();
    let command = ReflectCommand(world.reflection);
    assert_eq!(command.purpose(), Some(PURPOSE));
    assert!(command.honors_read_only() && command.has_model_only());
    let asks = |word: &str| command.model_only(&[Some(word.to_owned())]);
    assert_eq!([asks("show"), asks("--help")], [true, false]);
}

#[tokio::test]
async fn the_command_of_a_hook_is_the_users_to_say() {
    let (world, _) = world();
    let kept = &world.reflection.kept;
    kept.change_suggestions("/work/shop", |there| {
        there[0].does = Does::Hook {
            command: "task fmt".to_owned(),
            from: None,
        };
    })
    .await
    .unwrap();
    let waiting = world.reflection.waiting();
    let hook = waiting
        .iter()
        .find(|one| matches!(one.does, Does::Hook { .. }));
    let id = short(hook.unwrap()).to_owned();
    let (_, shown) = runs(&world, &["show", &id], "").await;
    assert!(
        shown.contains(".servo.json\n+ turn_end task fmt"),
        "{shown}"
    );
    let (code, said) = runs(&world, &["revise", &id], "rm -r x").await;
    assert!(
        code == 1 && said.contains("only the user can say"),
        "{said}"
    );
    let argv = ["revise", &id, "--as", "context_files"];
    let (code, _) = runs(&world, &argv, "Run `task fmt` when you are done").await;
    assert_eq!(code, 0);
}

#[tokio::test]
async fn what_is_right_outside_is_the_users_to_say() {
    let (world, _) = world();
    let kept = &world.reflection.kept;
    let fix = suggest::Fix {
        item: "API-42".to_owned(),
        command: "mcp-jira".to_owned(),
        wrong: "The limit is 100.".to_owned(),
        right: "The limit is 500.".to_owned(),
    };
    kept.change_suggestions("/work/shop", |there| {
        there[0].does = Does::Correct(fix.clone());
    })
    .await
    .unwrap();
    let waiting = world.reflection.waiting();
    let ours = waiting
        .iter()
        .find(|one| one.does == Does::Correct(fix.clone()));
    let id = short(ours.unwrap()).to_owned();
    let (_, shown) = runs(&world, &["show", &id], "").await;
    assert!(shown.contains("makes through an MCP server"), "{shown}");
    assert!(
        shown.contains("- The limit is 100.\n+ The limit is 500."),
        "{shown}"
    );
    for argv in [
        vec!["revise", &id],
        vec!["revise", &id, "--as", "context_files"],
    ] {
        let (code, said) = runs(&world, &argv, "The limit is 600.").await;
        assert_eq!(code, 1);
        assert!(
            said.contains("only the user can change what is right"),
            "{said}"
        );
    }
    let (code, _) = runs(&world, &["revise", &id, "--as", "outside"], "x").await;
    assert_eq!(code, 2);
    let (code, said) = runs(&world, &["note", &id, "It is 500 for now only"], "").await;
    assert_eq!(code, 0, "{said}");
}
