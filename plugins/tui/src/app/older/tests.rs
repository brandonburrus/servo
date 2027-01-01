use super::log::{BOTH, Dice, Log, everything, frame, opened, replay};
use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk::{
    CommittedPayload, HistoryPage, ReqId, StreamItem, ToolCallDelta, TransientPayload, TurnReason,
};

/// `log` as it reads with every page of it there, whichever way it came.
fn reads_the_same(log: &Log, cut: usize, what: &str) {
    for transcript in BOTH {
        let mut whole = opened(log.from(1), transcript);
        let mut paged = opened(log.from(cut), transcript);
        paged.put_in_front(log.between(1, cut));
        assert_eq!(everything(&mut paged), everything(&mut whole), "{what}");
        assert_eq!(paged.usage, whole.usage, "{what}");
        assert_eq!(paged.last, whole.last, "{what}");
        assert_eq!(paged.older, None, "{what}");
    }
}

fn shows(app: &mut App, words: &str) -> bool {
    everything(app).join("\n").contains(words)
}

fn two_turns() -> (Log, usize) {
    let mut log = Log::default();
    log.turn("first")
        .reply(None, "", &["a"])
        .call("a", 0)
        .reply(None, "The first answer.", &[])
        .turn_ends("first", TurnReason::Completed);
    let cut = log.next();
    log.turn("second")
        .reply(Some(3_000), "", &["b"])
        .call("b", 1)
        .reply(None, "The second answer.", &[])
        .turn_ends("second", TurnReason::Completed);
    (log, cut)
}

#[test]
fn an_older_page_reads_as_if_it_had_been_there() {
    let (log, cut) = two_turns();
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    assert_eq!(app.older, Some(cut as u64));
    assert!(shows(&mut app, "The second answer."));
    assert!(!shows(&mut app, "The first answer."));
    reads_the_same(&log, cut, "two turns");
}

#[test]
fn a_page_of_a_page_goes_in_front_of_both() {
    let (log, cut) = two_turns();
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    app.put_in_front(log.between(4, cut));
    assert_eq!(app.older, Some(4));
    app.put_in_front(log.between(1, 4));
    assert_eq!(app.older, None);
    let mut whole = opened(log.from(1), TranscriptVerbosity::Full);
    assert_eq!(everything(&mut app), everything(&mut whole));
}

/// A session whose log is shorter than a page has no older one.
#[test]
fn a_log_that_fits_a_page_has_nothing_older() {
    let (log, _) = two_turns();
    let mut app = opened(log.from(1), TranscriptVerbosity::Full);
    assert_eq!(app.older, None);
    assert_eq!(app.blocks.start(), 0);
    assert!(!everything(&mut app).iter().any(|row| row.trim() == "⋯"));
    let mut none = opened(HistoryPage::default(), TranscriptVerbosity::Full);
    assert_eq!(none.older, None);
    assert!(none.blocks.is_empty());
    everything(&mut none);
}

#[test]
fn a_page_that_begins_in_a_turn_shows_what_it_holds_and_joins_the_rest() {
    let mut log = Log::default();
    log.turn("asked")
        .reply(Some(2_000), "", &["a", "b"])
        .call("a", 0)
        .call("b", 0);
    let cut = log.next();
    log.reply(Some(4_000), "", &["c"])
        .call("c", 0)
        .reply(None, "All done.", &[])
        .turn_ends("asked", TurnReason::Completed);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Condensed);
    assert!(shows(&mut app, "Thought for 4.0s, then: Doing c"));
    assert!(!shows(&mut app, "asked"));
    app.put_in_front(log.between(1, cut));
    assert!(shows(&mut app, "Thought for 6.0s and ran 3 commands"));
    reads_the_same(&log, cut, "in a turn");
}

/// A router may choose anew for each reply, and the turn's row names them all.
#[test]
fn a_turn_names_the_models_of_all_its_replies_whichever_page_they_are_in() {
    let mut log = Log::default();
    log.turn("asked")
        .reply(None, "", &["a"])
        .routed("Fusion", &["one", "two"])
        .call("a", 0);
    let cut = log.next();
    log.reply(None, "", &["b"])
        .routed("Fusion", &["two", "three"])
        .call("b", 0)
        .reply(None, "All done.", &[])
        .routed("Fusion", &["one"])
        .turn_ends("asked", TurnReason::Completed)
        .turn("again")
        .reply(None, "Once more.", &[])
        .turn_ends("again", TurnReason::Completed);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Condensed);
    assert!(shows(&mut app, "Fusion used two, three and one"));
    app.put_in_front(log.between(1, cut));
    assert!(shows(&mut app, "Fusion used one, two and three"));
    let rows = everything(&mut app).join("\n");
    assert_eq!(rows.matches("Fusion used").count(), 1, "{rows}");
    reads_the_same(&log, cut, "a routed turn");

    // The names come after the log was read.
    let provider = app.model.split_once('/').map_or("", |(name, _)| name);
    let names = servo_agent_plugin_sdk::ModelNames::default()
        .with_model(format!("{provider}/one"), "Opus 5.6", true)
        .with_model(format!("{provider}/two"), "GPT-5.5", true);
    assert!(app.call_by(names.clone()));
    assert!(!app.call_by(names));
    assert!(shows(&mut app, "Fusion used Opus 5.6, GPT-5.5 and three"));
}

/// A plan is told outside the thinking, by the names a person knows the models by.
#[test]
fn a_remark_that_names_models_has_a_line_of_its_own() {
    let mut log = Log::default();
    log.turn("asked")
        .add(CommittedPayload::Notice {
            kind: NoticeKind::Feedback,
            message: "Fusion picked gpt-5-mini to answer, gpt-5 to check it".to_owned(),
            models: vec!["gpt-5-mini".to_owned(), "gpt-5".to_owned()],
        })
        .reply(Some(2_000), "Done.", &[])
        .turn_ends("asked", TurnReason::Completed);
    let mut app = opened(log.from(1), TranscriptVerbosity::Condensed);
    assert!(shows(
        &mut app,
        "✦ Fusion picked gpt-5-mini to answer, gpt-5 to check it"
    ));
    let provider = app.model.split_once('/').map_or("", |(name, _)| name);
    let names = servo_agent_plugin_sdk::ModelNames::default()
        .with_model(format!("{provider}/gpt-5"), "GPT-5", true)
        .with_model(format!("{provider}/gpt-5-mini"), "GPT-5 mini", true);
    app.call_by(names);
    assert!(shows(
        &mut app,
        "Fusion picked GPT-5 mini to answer, GPT-5 to check it"
    ));
}

#[test]
fn many_models_are_counted_after_the_first_two() {
    let mut log = Log::default();
    log.turn("asked")
        .reply(None, "Done.", &[])
        .routed("Fusion", &["one", "two", "three", "four"])
        .turn_ends("asked", TurnReason::Completed);
    let mut app = opened(log.from(1), TranscriptVerbosity::Condensed);
    assert!(shows(&mut app, "Fusion used one, two and 2 more"));
}

/// What a command came to is in the page, and what was run is in the one before it.
#[test]
fn a_page_that_begins_in_a_call_leaves_the_call_to_the_page_before() {
    let mut log = Log::default();
    log.turn("asked")
        .reply(None, "", &["a"])
        .call_starts("a")
        .nested_starts("a", "job", &["start", "sleep 5"]);
    let cut = log.next();
    log.nested_ends("a", "job", 0)
        .call_ends("a", 0)
        .reply(None, "All done.", &[])
        .turn_ends("asked", TurnReason::Completed);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    let rows = everything(&mut app).join("\n");
    assert!(rows.contains("All done."), "{rows}");
    for invented in ["Error:", "arguments", "printed this"] {
        assert!(!rows.contains(invented), "{rows}");
    }
    reads_the_same(&log, cut, "in a call");
    let mut joined = opened(log.from(cut), TranscriptVerbosity::Condensed);
    joined.put_in_front(log.between(1, cut));
    assert!(shows(&mut joined, "Started 1 background job"));
}

/// The one whose arguments made no sense never started, in whichever page that is.
#[test]
fn a_call_that_never_ran_says_nothing_in_a_page_either() {
    let mut log = Log::default();
    log.turn("asked");
    let cut = log.next();
    log.reply(None, "", &["bad"])
        .call_ends("bad", 2)
        .turn_ends("asked", TurnReason::Completed);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    assert!(!shows(&mut app, "Error:"));
    assert!(!shows(&mut app, "bad printed this"));
    reads_the_same(&log, cut, "a call that never ran");
}

#[test]
fn a_page_that_begins_in_a_command_of_the_persons_joins_it() {
    let mut log = Log::default();
    log.shell_starts("mine");
    let cut = log.next();
    log.shell_ends("mine")
        .turn("asked")
        .reply(None, "Yes.", &[]);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    assert!(!shows(&mut app, "Error:"));
    assert!(!shows(&mut app, "mine printed this"));
    reads_the_same(&log, cut, "in a command of the person's");
}

#[test]
fn a_page_that_begins_in_an_agents_run_names_it_by_number_until_it_is_joined() {
    let mut log = Log::default();
    log.turn("asked").agent("1", "reviewer");
    let in_the_run = log.next();
    log.agent_ends("1", AgentState::Finished);
    let before_the_answer = log.next();
    log.agent_answers("1", "It is fine.")
        .reply(None, "Good.", &[])
        .turn_ends("asked", TurnReason::Completed);

    let mut app = opened(log.from(in_the_run), TranscriptVerbosity::Full);
    assert!(shows(&mut app, "Agent 1 completed"));
    app.put_in_front(log.between(1, in_the_run));
    assert!(shows(&mut app, "reviewer agent completed"));

    let mut app = opened(log.from(before_the_answer), TranscriptVerbosity::Full);
    assert!(shows(&mut app, "Agent 1 answered"));
    app.put_in_front(log.between(in_the_run, before_the_answer));
    assert!(shows(&mut app, "Agent 1 completed"));
    app.put_in_front(log.between(1, in_the_run));
    assert!(shows(&mut app, "reviewer agent completed"));

    for cut in [in_the_run, before_the_answer] {
        reads_the_same(&log, cut, "in an agent's run");
    }
}

/// The agent goes on after the page is there, and what is said of it then needs what the
/// page before says as well.
#[test]
fn an_agent_that_started_in_an_older_page_is_named_when_it_ends() {
    let mut log = Log::default();
    log.turn("asked")
        .agent("1", "reviewer")
        .turn_ends("asked", TurnReason::Completed);
    let cut = log.next();
    log.turn("more");
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    app.put_in_front(log.between(1, cut));
    let open = log.events.len();
    log.agent_ends("1", AgentState::Finished)
        .agent_answers("1", "It is fine.");
    for event in &log.events[open..] {
        app.apply(live(event.clone()));
    }
    assert!(shows(&mut app, "reviewer agent completed"));
    let mut whole = opened(log.from(1), TranscriptVerbosity::Full);
    let report = |app: &App| {
        app.blocks.iter().find_map(|block| match block {
            Block::Report { took_ms, state, .. } => Some((*took_ms, *state)),
            _ => None,
        })
    };
    assert_eq!(report(&app), report(&whole));
    assert_eq!(
        report(&whole),
        Some((Some(1_000), Some(AgentState::Finished)))
    );
    let _ = everything(&mut whole);
}

#[test]
fn a_page_that_begins_at_a_compaction_reads_the_same() {
    let mut log = Log::default();
    log.turn("asked")
        .reply(None, "Yes.", &[])
        .turn_ends("asked", TurnReason::Completed);
    let cut = log.next();
    log.add(CommittedPayload::Notice {
        kind: NoticeKind::Compaction,
        message: "Compacted 12 messages.".to_owned(),
        models: Vec::new(),
    })
    .turn("more")
    .reply(None, "Certainly.", &[]);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    assert!(shows(&mut app, "Compacted 12 messages."));
    reads_the_same(&log, cut, "at a compaction");
}

/// Whatever a log holds and wherever its pages begin, they come to what the whole of it does.
#[test]
fn a_log_reads_the_same_in_pages_as_whole() {
    for seed in 0..12 {
        let mut dice = Dice::new(seed);
        let turns = 2 + dice.roll(6);
        let log = Log::random(&mut dice, turns);
        let pages = 1 + dice.roll(4);
        let cuts = log.cuts(&mut dice, pages);
        for transcript in BOTH {
            let mut whole = opened(log.from(1), transcript);
            let mut paged = opened(log.from(cuts[0]), transcript);
            for (index, &end) in cuts.iter().enumerate() {
                // What is drawn between two pages has to give way to the joined rows.
                everything(&mut paged);
                let start = cuts.get(index + 1).copied().unwrap_or(1);
                paged.put_in_front(log.between(start, end));
            }
            assert_eq!(
                everything(&mut paged).join("\n"),
                everything(&mut whole).join("\n"),
                "seed {seed}, cut at {cuts:?}"
            );
            assert_eq!(paged.usage, whole.usage, "seed {seed}");
            assert_eq!(paged.last, whole.last, "seed {seed}");
        }
    }
}

fn live(event: Event) -> StreamItem {
    StreamItem::Event {
        event: Box::new(event),
        queued_at_unix_us: None,
    }
}

fn delta(reasoning: &str, text: &str, call: Option<ToolCallDelta>) -> StreamItem {
    let some = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    live(Event::transient(TransientPayload::ModelDelta {
        req_id: ReqId::from("r".to_owned()),
        block: None,
        reasoning: some(reasoning),
        text: some(text),
        tool_call_delta: call,
        opaque: None,
    }))
}

/// A session with a turn that runs, whose blocks an older page goes in front of.
struct Under {
    app: App,
    log: Log,
    cut: usize,
}

impl Under {
    fn new(transcript: TranscriptVerbosity) -> Self {
        let (mut log, cut) = two_turns();
        log.turn("third");
        let app = opened(log.from(cut), transcript);
        Self { app, log, cut }
    }

    fn page_comes(&mut self) {
        let before = self.app.blocks.start();
        self.app.put_in_front(self.log.between(1, self.cut));
        assert_eq!(self.app.older, None);
        assert!(self.app.blocks.start() < before, "a page came");
    }

    /// The words of the block numbered `at`.
    fn words(&self, at: usize) -> &str {
        match self.app.blocks.get(at) {
            Some(
                Block::User { text, .. } | Block::Reply { text, .. } | Block::Note { text, .. },
            ) => text,
            Some(Block::Tool(tool)) => &tool.command,
            Some(Block::Warning { message, .. }) => message,
            Some(Block::Output(text)) => text,
            _ => "no such block",
        }
    }

    fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.app.key(KeyEvent::new(code, modifiers));
    }
}

#[test]
fn the_reply_being_written_goes_on_in_its_own_block() {
    let mut under = Under::new(TranscriptVerbosity::Full);
    under.app.apply(delta("", "The third", None));
    let at = under.app.reply.expect("a reply");
    under.page_comes();
    under.app.apply(delta("", " answer.", None));
    assert_eq!(under.app.reply, Some(at));
    assert_eq!(under.words(at), "The third answer.");
}

#[test]
fn a_thought_goes_on_counting_in_its_own_block() {
    let mut under = Under::new(TranscriptVerbosity::Full);
    under.app.apply(delta("hm", "", None));
    let at = under.app.reply.expect("a reply");
    under.page_comes();
    under.app.tick_thought(Duration::from_secs(7));
    assert!(matches!(
        under.app.blocks.get(at),
        Some(Block::Reply { thought: Some(wait), .. }) if *wait == Duration::from_secs(7)
    ));
}

#[test]
fn a_call_being_written_goes_on_in_its_own_row() {
    let mut under = Under::new(TranscriptVerbosity::Full);
    let piece = |arguments: &str, first: bool| {
        delta(
            "",
            "",
            Some(ToolCallDelta::new(
                0,
                first.then(|| CallId::new("c")),
                first.then(|| "bash".to_owned()),
                Some(arguments.to_owned()),
            )),
        )
    };
    under.app.apply(piece(r#"{"command":"cargo"#, true));
    let at = under.app.composing[0].block.expect("a row");
    under.page_comes();
    under.app.apply(piece(" test", false));
    assert_eq!(under.words(at), "cargo test");
    let count = under.app.blocks.end();
    let mut log = under.log.clone();
    log.call_starts("c");
    under
        .app
        .apply(live(log.events.pop().expect("the call starts")));
    assert_eq!(under.app.blocks.end(), count, "it starts in the same row");
    assert_eq!(under.words(at), "do c");
}

#[test]
fn a_compaction_says_how_it_went_where_it_said_it_was_running() {
    for by in [Compactor::Session, Compactor::Command] {
        let mut under = Under::new(TranscriptVerbosity::Full);
        under.app.compaction_running(by, "Compacting.");
        let at = under.app.blocks.end() - 1;
        under.page_comes();
        under.app.compacted(by, "Compacted 3 messages.");
        assert_eq!(under.words(at), "Compacted 3 messages.", "{by:?}");
        assert_eq!(under.app.blocks.end(), at + 1, "{by:?}");
    }
}

#[test]
fn a_command_keeps_its_line_and_what_it_said() {
    let mut under = Under::new(TranscriptVerbosity::Full);
    under.app.slashed("/help");
    let line = under.app.blocks.end() - 1;
    under.app.said("The help.");
    under.page_comes();
    under.app.command_failed("it broke", "try again");
    assert!(matches!(
        under.app.blocks.get(line),
        Some(Block::User { ran: false, text, .. }) if text == "/help"
    ));
    let own = under.app.take_own();
    assert!(
        matches!(&own[..], [Block::Output(said), Block::Failure { .. }] if said == "The help.")
    );
    assert_eq!(under.words(line), "/help");
}

#[test]
fn the_warnings_a_session_opened_with_are_the_ones_that_go() {
    let (log, cut) = two_turns();
    let mut app = App::new("a/model".to_owned(), History::at(None));
    replay(
        &mut app,
        log.from(cut),
        &[Warning::new("Opened with this", "do something")],
    );
    app.put_in_front(log.between(1, cut));
    let (said, count) = (app.startup_warnings.clone(), app.blocks.len());
    assert!(matches!(&app.blocks[said.start], Block::Warning { .. }));
    app.clear_startup_warnings();
    assert_eq!(app.blocks.len(), count - 1);
    let mut whole = opened(log.from(1), app.transcript);
    app.opened("/work/project");
    app.palette = whole.palette.clone();
    assert_eq!(everything(&mut app), everything(&mut whole));
}

#[test]
fn the_turn_that_runs_goes_on_from_the_block_it_began_at() {
    let mut under = Under::new(TranscriptVerbosity::Condensed);
    let began = under.app.turn_start;
    let first = under.app.blocks.end();
    under.page_comes();
    assert_eq!(under.app.turn_start, began);
    // The commands of the turn before are folded, and the one that runs is not.
    let mut log = under.log.clone();
    log.call_starts("now");
    under.app.apply(live(log.events.pop().expect("an event")));
    let unit = *units(under.app.blocks.all(), under.app.transcript)
        .last()
        .expect("a unit");
    let normal = group_normal_start(under.app.blocks.all(), true, under.app.turn_start, unit);
    assert_eq!(normal, first);
}

#[test]
fn what_is_open_stays_open() {
    // The reasoning of a reply.
    let mut under = Under::new(TranscriptVerbosity::Full);
    let reply = under
        .app
        .blocks
        .rposition(|block| matches!(block, Block::Reply { reasoning, .. } if !reasoning.is_empty()))
        .expect("a reply that thought");
    let reply = Spot::Block(reply);
    under.app.newest = Some(reply);
    under.press(KeyCode::Char('o'), KeyModifiers::CONTROL);
    under.press(KeyCode::Enter, KeyModifiers::NONE);
    assert!(under.app.open.has(reply));
    under.page_comes();
    assert!(under.app.open.has(reply));
    assert!(shows(&mut under.app, "weighing it"));
    under.press(KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        !shows(&mut under.app, "weighing it"),
        "the same key closes it"
    );

    // A command's output.
    let mut under = Under::new(TranscriptVerbosity::Full);
    let tool = under
        .app
        .blocks
        .rposition(|block| matches!(block, Block::Tool(_)))
        .expect("a command");
    under.app.newest = Some(Spot::Block(tool));
    under.press(KeyCode::Char('o'), KeyModifiers::CONTROL);
    under.page_comes();
    under.press(KeyCode::Enter, KeyModifiers::NONE);
    assert!(matches!(&under.app.blocks[tool], Block::Tool(tool) if tool.expanded));
    assert_eq!(under.words(tool), "do b");
}

/// What a person ran opens on its own, unless they closed it with the rest.
#[test]
fn what_was_closed_stays_closed_in_a_page_that_comes_later() {
    for closes in [false, true] {
        let mut log = Log::default();
        log.shell("mine");
        let cut = log.next();
        log.turn("asked").reply(None, "Yes.", &[]);
        let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
        if closes {
            app.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
        app.put_in_front(log.between(1, cut));
        assert_eq!(shows(&mut app, "and this"), !closes);
    }
}

/// A group that is cut in two by the page is one again, and as open as its part was.
#[test]
fn an_open_group_takes_the_rest_of_it_in() {
    let mut log = Log::default();
    log.turn("asked").reply(None, "", &["a"]).call("a", 0);
    let cut = log.next();
    log.reply(None, "", &["b"])
        .call("b", 0)
        .reply(None, "Done.", &[]);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Condensed);
    let seam = app.blocks.start();
    app.newest = Some(Spot::Group(seam));
    app.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
    app.key(KeyEvent::from(KeyCode::Enter));
    assert!(app.open.has(Spot::Group(seam)));
    app.put_in_front(log.between(1, cut));
    let whole = Spot::Group(seam - 1);
    assert!(app.open.has(whole));
    assert_eq!(app.cursor, Some(whole), "the cursor is on what it became");
    for command in ["do a", "do b"] {
        assert!(shows(&mut app, command), "{command}");
    }
    app.key(KeyEvent::from(KeyCode::Enter));
    assert!(!app.open.has(whole));
}

/// What changed before the page came is still drawn anew, and nothing else is.
#[test]
fn what_is_to_be_drawn_again_stays_so() {
    let mut under = Under::new(TranscriptVerbosity::Full);
    frame(&mut under.app, 80, 200);
    let tool = under
        .app
        .blocks
        .rposition(|block| matches!(block, Block::Tool(_)))
        .expect("a command");
    if let Some(Block::Tool(changed)) = under.app.blocks.get_mut(tool) {
        changed.command = "changed here".to_owned();
    }
    under.app.touch(tool);
    under.app.push_block(Block::Output("added here".to_owned()));
    under.page_comes();
    assert_eq!(under.app.touched, [tool]);
    assert_eq!(under.app.dirty, under.app.blocks.end() - 1);
    let rows = frame(&mut under.app, 80, 200).join("\n");
    assert!(rows.contains("changed here"), "{rows}");
    assert!(rows.contains("added here"), "{rows}");
    assert!(rows.contains("The first answer."), "{rows}");
}

/// What names a block by its number names the right one while older ones are not loaded.
#[test]
fn the_newest_line_and_the_reply_that_is_written_are_found_in_a_part_of_the_log() {
    let (mut log, cut) = two_turns();
    log.turn("third");
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    app.reply_text().push_str("It is on its way.");
    app.failed("the model failed", "try again");
    let unmarked: Vec<&str> = app
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::User {
                text, ran: false, ..
            } => Some(&**text),
            _ => None,
        })
        .collect();
    assert_eq!(unmarked, ["third"]);
}

/// The session records that a turn failed right after the error, so a page can begin between.
#[test]
fn a_failure_is_said_once_where_a_page_ends_between_its_two_records() {
    let mut log = Log::default();
    log.turn("asked");
    log.add(CommittedPayload::ModelError {
        req_id: servo_agent_plugin_sdk::ReqId::from("r1".to_owned()),
        error_kind: servo_agent_plugin_sdk::ErrorKind::new(
            servo_agent_plugin_sdk::ErrorKind::STREAM,
        ),
        status: None,
        message: "it went away".to_owned(),
    });
    let cut = log.next();
    log.add(CommittedPayload::Warning {
        code: "turn.failed".to_owned(),
        message: "it went away".to_owned(),
        hint: Some("try again".to_owned()),
    });
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    let warned = |app: &App| {
        let warnings = app.blocks.iter();
        warnings
            .filter(|block| matches!(block, Block::Warning { .. }))
            .count()
    };
    assert_eq!(warned(&app), 1);
    app.put_in_front(log.between(1, cut));
    assert_eq!(warned(&app), 0);
}
