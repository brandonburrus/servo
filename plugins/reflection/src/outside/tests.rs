use std::sync::Arc;

use servo_agent_plugin_sdk::{PastPart, PastSession, Sheet, SlashCommand as _};

use super::*;
use crate::kept::now;
use crate::settings::Change;
use crate::slash::ReflectSlash;
use crate::suggest::{Does, State};
use crate::testing::at_once;
use crate::testing::{
    Does as Do, HOUR, Screen, World, drawn, jira, lines, ran, replied, settings, typed,
};

const READ: &str = "mcp-jira get_issue --key API-42";
const SAID: &str = "the ticket is wrong, the limit is 500";
const TOOLS: &[(&str, bool)] = &[("get_issue", true), ("edit_issue", false)];

fn world(tools: &[(&str, bool)]) -> World {
    let mut settings = settings();
    settings.changes = vec![Change::Memory, Change::Outside];
    let world = World::with(settings);
    world.servers.0.lock().unwrap().push(jira(tools));
    world
}

/// The ticket was read, and then corrected.
fn corrected() -> Vec<PastPart> {
    vec![
        typed(1, "build API-42"),
        ran(2, READ, true),
        replied(3, "The limit is 100."),
        typed(4, SAID),
        replied(5, "Then it is 500."),
    ]
}

fn seen(read: u64, item: &str, said: (u64, &str), asked: Option<(u64, &str)>) -> Value {
    let quote = |(n, text): (u64, &str)| json!({ "n": n, "text": text });
    json!({ "lessons": [], "used": [], "outside": [
        { "read": read, "item": item, "quotes": [quote(said)], "asked": asked.map(quote) },
    ] })
}

fn right() -> Value {
    json!({ "wrong": "The limit is 100 requests.", "right": "The limit is 500 requests.",
        "all_said": true })
}

async fn read(world: &World, past: &PastSession) -> String {
    let (reflection, session) = (&world.reflection, world.session.as_ref());
    let done = reflection
        .read(Some(world.notes.as_ref()), session, past)
        .await;
    assert_eq!(done, Ok(true));
    let passes = reflection.kept.about(&past.id).unwrap().passes;
    passes.last().expect("a pass").dropped.join("\n")
}

fn given(seq: u64, line: &str, given: &str) -> PastPart {
    let command = PastCommand::new(line, Some(true)).with_given(Some(given.to_owned()));
    PastPart::new(seq, PastWhat::Command(command))
}

#[test]
fn an_item_counts_when_it_was_read_and_then_corrected() {
    let servers = [jira(&[
        ("get_issue", true),
        ("list", true),
        ("edit_issue", false),
    ])];
    let try_it = |parts: Vec<PastPart>, answer: Value| {
        let until = parts.last().map_or(0, |part| part.seq);
        let text = Text::new(
            servo_agent_plugin_sdk::PastText::new(parts, until),
            u64::MAX,
            0,
        );
        let (found, dropped) = check(&answer.to_string(), &text, &servers);
        match found.into_iter().next() {
            Some(wrong) => Ok(wrong),
            None => Err(dropped[0]),
        }
    };
    let good = seen(2, "API-42", (4, SAID), None);
    let wrong = try_it(corrected(), good.clone()).unwrap();
    assert_eq!((wrong.server(), &*wrong.item), ("jira", "API-42"));
    let with = |more: PastPart| {
        let mut parts = corrected();
        parts.push(more);
        try_it(parts, good.clone())
    };
    // What came later: a read, another item, a failed call, a call of another server.
    for line in [
        "mcp-jira list --query API-42",
        "mcp-jira edit_issue --key API-421",
        "mcp-docs edit_issue --key API-42",
        "mcp-jira get_issue --key API-42 | head",
    ] {
        assert!(with(ran(6, line, true)).is_ok(), "{line}");
    }
    assert!(with(ran(6, "mcp-jira edit_issue --key API-42", false)).is_ok());
    for part in [
        ran(6, "mcp-jira edit_issue --key API-42 --limit 500", true),
        ran(6, "date && (mcp-jira edit_issue --key api-42)", true),
        given(
            6,
            "mcp-jira edit_issue --json - <<'END'",
            r#"{"key":"API-42"}"#,
        ),
        // A tool that is not known may write.
        ran(6, "mcp-jira rename --key API-42", true),
    ] {
        assert_eq!(with(part), Err(WRITTEN));
    }

    for (answer, why) in [
        (seen(1, "API-42", (4, SAID), None), NOT_READ),
        (seen(2, "API-4", (4, SAID), None), NOT_READ),
        (seen(2, "--", (4, SAID), None), NOT_READ),
        (seen(2, &"a".repeat(101), (4, SAID), None), NOT_READ),
        (
            seen(2, "API-42", (4, "the limit is 900"), None),
            NOT_CORRECTED,
        ),
        (seen(2, "API-42", (1, "build"), None), NOT_CORRECTED),
        (seen(2, "API-42", (5, "it is 500"), None), NOT_CORRECTED),
        (
            seen(2, "API-42", (4, SAID), Some((1, "build"))),
            NOT_CORRECTED,
        ),
        (
            seen(2, "API-42", (4, SAID), Some((3, "is it so"))),
            NOT_CORRECTED,
        ),
        (
            seen(2, "API-42", (4, SAID), Some((5, "it is 500"))),
            NOT_CORRECTED,
        ),
    ] {
        assert_eq!(try_it(corrected(), answer.clone()), Err(why), "{answer}");
    }
    let mut none = good.clone();
    none["outside"][0]["quotes"] = json!([]);
    let text = Text::new(
        servo_agent_plugin_sdk::PastText::new(corrected(), 5),
        u64::MAX,
        0,
    );
    assert_eq!(check(&none.to_string(), &text, &servers), (vec![], vec![]));

    let first = |part: PastPart| {
        let mut parts = corrected();
        parts[1] = part;
        try_it(parts, good.clone())
    };
    let failed = first(ran(2, READ, false));
    let both = first(ran(2, &format!("{READ}; mcp-docs get"), true));
    let other = first(ran(2, "gh issue view API-42", true));
    assert_eq!(
        [failed, both, other],
        [Err(NOT_READ), Err(NOT_READ), Err(NOT_READ)]
    );
    let json = first(given(
        2,
        "mcp-jira get_issue --json - <<'END'",
        r#"{"key":"API-42"}"#,
    ));
    assert!(json.unwrap().input().contains(r#"{\"key\":\"API-42\"}"#));
    let answer = seen(2, "API-42", (4, SAID), Some((3, "the limit is 100")));
    let asked = try_it(corrected(), answer).unwrap();
    assert!(asked.input().contains("agent_asked"));
}

#[tokio::test]
async fn a_corrected_ticket_is_suggested_and_a_session_of_its_own_changes_it() {
    let world = world(TOOLS);
    let past = world.had("ses_a", 5 * HOUR, corrected());
    let mut answer = seen(2, "API-42", (4, SAID), None);
    // The same words are no lesson besides.
    answer["lessons"] = json!([{ "kind": "said", "quotes": [{ "n": 4, "text": "the limit is 500" }],
        "failed": null, "passed": null, "memory": null, "known": null, "costly": null }]);
    world.says(&answer);
    world.says(&right());
    assert_eq!(read(&world, &past).await, "");
    let asked = world.asked();
    assert_eq!(asked.len(), 2);
    assert!(asked[0].instructions.contains(LOOKS));
    assert_eq!(asked[1].instructions, INSTRUCTIONS);
    assert!(asked[1].input.contains(READ) && !asked[1].input.contains("build API-42"));

    let id = world.reflection.suggestions()[0].id.clone();
    let row: &'static str = format!("suggestion:{id}").leak();
    let mut screen = Screen {
        opens: Some("ses_new"),
        ..Screen::doing([Do::Act("accept", row), Do::Back])
    };
    let slash = ReflectSlash::On(Arc::clone(&world.reflection));
    slash.run("", &screen, world.handle()).await.unwrap();
    let pages = std::mem::take(&mut *screen.shown.pages.lock().unwrap());
    assert!(drawn(&pages[0]).contains("- Update API-42?: ticket"));
    let servo_agent_plugin_sdk::PageContent::Browser { sheets, .. } = &pages[0].content else {
        panic!("it has rows");
    };
    let page = lines(sheets.read(1, Sheet::Details)).join("\n");
    assert_eq!(
        page.lines().take(8).collect::<Vec<_>>(),
        [
            "# API-42 in jira",
            "-The limit is 100 requests.",
            "+The limit is 500 requests.",
            "# You said",
            &format!("\"{SAID}\""),
            "",
            "Servo makes this change through the jira MCP server.",
            "It asks you once more, with the exact change, before anything is sent.",
        ]
    );
    let went = screen.went.lock().unwrap().join("\n");
    for says in [
        "Aside",
        PURPOSE,
        "only_command: Some(\"mcp-jira\")",
        "- Item: API-42",
    ] {
        assert!(went.contains(says), "{says} in {went}");
    }
    assert!(!went.contains("the ticket is wrong"), "{went}");
    assert!(screen.told()[0].starts_with("A session in the background"));
    let there = world.reflection.kept.suggestions("/work/shop").unwrap();
    assert_eq!(there[0].state, State::Accepted);

    // One that cannot be started leaves it where it is.
    let kept = &world.reflection.kept;
    kept.change_suggestions("/work/shop", |there| there[0].state = State::Waits)
        .await
        .unwrap();
    screen = Screen::doing([Do::Act("accept", row), Do::Back]);
    slash.run("", &screen, world.handle()).await.unwrap();
    assert!(screen.told()[0].starts_with("Nothing was accepted"));
    assert_eq!(
        kept.suggestions("/work/shop").unwrap()[0].state,
        State::Waits
    );
}

#[tokio::test]
async fn what_the_server_cannot_change_becomes_a_memory() {
    let world = world(&[("get_issue", true)]);
    let next = async |id: &str, parts: Vec<PastPart>, answer: &Value, wrote: &Value| {
        let past = world.had(id, 5 * HOUR, parts);
        world.says(answer);
        world.says(wrote);
        read(&world, &past).await
    };
    let good = seen(2, "API-42", (4, SAID), None);
    assert_eq!(next("ses_a", corrected(), &good, &right()).await, "");
    let edits = world.edits();
    assert!(world.reflection.suggestions().is_empty());
    let servo_agent_plugin_sdk::MemoryWhat::Save { about, .. } = &edits[0].change.what else {
        panic!("it is saved");
    };
    assert_eq!(
        about,
        "The limit is 500 requests. API-42 in jira says something else."
    );
    assert_eq!(edits[0].change.name, "jira-api-42");
    let why = edits[0].waits.as_deref().unwrap();
    assert!(why.contains("from an MCP call"), "{why}");

    // With its name in their words it is saved at once.
    let mut named = corrected();
    named[3] = typed(4, "API-42 is wrong, the limit is 500");
    let answer = seen(2, "API-42", (4, "the limit is 500"), None);
    assert_eq!(next("ses_b", named, &answer, &right()).await, "");
    assert_eq!(world.edits()[1].waits, None);
    let mut partly = right();
    partly["all_said"] = json!(false);
    assert_eq!(next("ses_c", corrected(), &good, &partly).await, "");
    let why = world.edits()[2].waits.clone().unwrap();
    assert!(why.contains("do not say all"), "{why}");

    // What they only agreed to is none, and neither is what nobody can tell.
    let mut agreed = corrected();
    agreed[2] = replied(3, "It says 100, shall it be 500?");
    agreed[3] = typed(4, "yes");
    let answer = seen(2, "API-42", (4, "yes"), Some((3, "shall it be 500?")));
    let why = next("ses_d", agreed.clone(), &answer, &right()).await;
    assert!(why.contains("only the model said it"), "{why}");
    let unclear = json!({ "wrong": "", "right": "", "all_said": false });
    let why = next("ses_e", corrected(), &good, &unclear).await;
    assert!(why.contains("not clear"), "{why}");
    assert_eq!(world.edits().len(), 3);

    // The server can write by now, and then their yes is enough.
    *world.servers.0.lock().unwrap() = vec![jira(TOOLS)];
    assert_eq!(next("ses_f", agreed, &answer, &right()).await, "");
    let screen = Screen::doing([Do::Back]);
    let slash = ReflectSlash::On(Arc::clone(&world.reflection));
    slash.run("", &screen, world.handle()).await.unwrap();
    let pages = screen.shown.pages.lock().unwrap();
    let servo_agent_plugin_sdk::PageContent::Browser { sheets, .. } = &pages[0].content else {
        panic!("it has rows");
    };
    let page = lines(sheets.read(1, Sheet::Details)).join("\n");
    assert!(
        page.contains("# The model asked\n\"shall it be 500?\"\n# You said\n\"yes\""),
        "{page}"
    );
}

#[tokio::test]
async fn an_item_has_one_suggestion_for_two_weeks() {
    let world = world(TOOLS);
    let next = async |id: &str, wrote: &Value| {
        let past = world.had(id, 5 * HOUR, corrected());
        world.says(&seen(2, "API-42", (4, SAID), None));
        world.says(wrote);
        read(&world, &past).await
    };
    let fixed = || match &world.reflection.suggestions()[..] {
        [one] => match &one.does {
            Does::Correct(fix) => fix.right.clone(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(next("ses_a", &right()).await, "");
    let again = next("ses_b", &right()).await;
    assert!(again.contains("suggested already"), "{again}");
    // What was said last is what holds.
    let mut other = right();
    other["right"] = json!("The limit is 600 requests.");
    assert_eq!(next("ses_c", &other).await, "");
    assert_eq!(fixed(), "The limit is 600 requests.");

    let kept = &world.reflection.kept;
    let change = |change: &(dyn Fn(&mut crate::suggest::Suggestion) + Sync)| {
        at_once(kept.change_suggestions("/work/shop", |there| change(&mut there[0]))).unwrap();
    };
    change(&|one| one.state = State::Declined);
    let declined = next("ses_d", &other).await;
    assert!(declined.contains("declined it"), "{declined}");
    change(&|one| (one.state, one.at) = (State::Waits, now() - 15 * 24 * HOUR));
    assert!(world.reflection.suggestions().is_empty(), "it is too old");
    assert_eq!(next("ses_e", &other).await, "");
    assert_eq!(fixed(), "The limit is 600 requests.");

    // The server is gone since, or can only read.
    let page = async || {
        let screen = Screen::doing([Do::Back]);
        let slash = ReflectSlash::On(Arc::clone(&world.reflection));
        slash.run("", &screen, world.handle()).await.unwrap();
        screen.page()
    };
    *world.servers.0.lock().unwrap() = vec![jira(&[("get_issue", true)])];
    assert!(page().await.contains("Update API-42?: has no place"));
    world.servers.0.lock().unwrap().clear();
    assert!(page().await.contains("Update API-42?: has no place"));
}

#[tokio::test]
async fn it_is_not_looked_for_when_the_kind_is_off() {
    let world = World::with(settings());
    let mut parts = corrected();
    parts[1] = given(2, "mcp-jira get_issue --json - <<'END'", "the arguments");
    let past = world.had("ses_a", 5 * HOUR, parts);
    world.says(&seen(2, "API-42", (4, SAID), None));
    read(&world, &past).await;
    let asked = &world.asked()[0];
    assert!(!asked.instructions.contains("`outside`"));
    assert!(!asked.input.contains("the arguments"));
    assert_eq!(world.asked().len(), 1);
}
