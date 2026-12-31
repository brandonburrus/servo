use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_sdk::palette::Palette;
use servo_agent_sdk::protocol::connection::HandoffDraft;
use servo_agent_sdk::{OffersState, TranscriptVerbosity};
use tokio::sync::oneshot;

use super::*;
use crate::app::App;
use crate::app::modal::Shown;
use crate::history::History;

/// What comes back once the message is sent.
type Answer = oneshot::Receiver<(Box<Screen>, Draft)>;

const MESSAGE: &str = "Finish the refund flow in the shop.\n\nDone: refunds are created in \
                       src/refunds.rs.\n\nNext: build the refund page.";

fn model(id: &str, name: &str) -> OfferedModel {
    let levels = ["low", "medium", "high", "xhigh"].map(str::to_owned);
    OfferedModel::new(id)
        .with_display_name(Some(name.to_owned()))
        .with_efforts(Some(levels.to_vec()))
        .with_effort(Some("medium".to_owned()))
        .with_featured(true)
}

fn offers() -> ModelOffers {
    let anthropic = vec![
        model("fable-5-2", "Fable 5.2").with_unusable(Some(Unusable::NoTools)),
        model("opus-5-6", "Opus 5.6"),
        model("haiku-5-5", "Haiku 5.5").with_unusable(Some(Unusable::WindowTooSmall)),
        model("sonnet-5-6", "Sonnet 5.6"),
    ];
    let openai = vec![model("gpt-6.2-sol", "gpt-6.2-sol")];
    ModelOffers::new(
        "anthropic/opus-5-6",
        vec![
            ProviderOffers::new("anthropic", OffersState::Listed, anthropic),
            ProviderOffers::new("openai", OffersState::Listed, openai),
        ],
    )
    .with_conversation_tokens(400_000)
}

fn agents() -> Vec<HelpEntry> {
    let reviewer = TakesHandoff::new("Read only")
        .with_model(Some("anthropic/haiku-5-5".to_owned()))
        .with_effort(Some("high".to_owned()));
    vec![
        HelpEntry::new("reviewer", "Reads a change and says what is wrong").with_handoff(reviewer),
        HelpEntry::new("builder", "Builds one part").with_handoff(TakesHandoff::new("")),
    ]
}

fn workflows() -> Vec<HelpEntry> {
    let inputs = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    let build = TakesHandoff::new("4 steps, asks for branch").with_inputs(inputs(&["task"]));
    let port = TakesHandoff::new("2 steps").with_inputs(inputs(&["from", "to"]));
    vec![
        HelpEntry::new("build-and-review", "Builds a change").with_handoff(build),
        HelpEntry::new("port", "Ports a file").with_handoff(port),
        HelpEntry::new("nightly", "Checks everything").with_handoff(TakesHandoff::new("3 steps")),
    ]
}

fn from(going: Going) -> From {
    From {
        model: "anthropic/opus-5-6".to_owned(),
        effort: Some("high".to_owned()),
        title: Some("Refunds for the shop".to_owned()),
        going,
    }
}

fn choices_of(offers: ModelOffers) -> Choices {
    let names = ModelNames::default();
    let from = from(Going::default());
    Choices::new(&from, offers, agents(), workflows(), &names)
}

fn screen_with(going: Going, to: To, written: &HandoffDraft) -> Screen {
    let keymap = Arc::new(Keymap::default());
    let choices = choices_of(offers());
    Screen::new(keymap, from(going), choices, to, written, 24)
}

fn screen() -> Screen {
    let written = HandoffDraft::new(MESSAGE, false);
    screen_with(Going::default(), To::Session(0), &written)
}

/// The surface with `screen` up, for long enough to take a key.
fn up(screen: Screen) -> (App, Answer) {
    let mut app = App::new("anthropic/opus-5-6".to_owned(), History::at(None));
    app.transcript = TranscriptVerbosity::Full;
    app.input.insert("written before");
    let (heard, answer) = oneshot::channel();
    let screen = Box::new(screen);
    app.show_modal(Shown::Handoff { screen, heard });
    drawn(&mut app, 80, 24);
    app.caught_up();
    app.read_the_box();
    (app, answer)
}

fn drawn(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a backend");
    let mut settled = crate::view::Settled::default();
    terminal
        .draw(|frame| settled = crate::view::draw(frame, &crate::view::View::from(&*app)))
        .expect("draws");
    app.settle(settled);
    let buffer = terminal.backend().buffer();
    let row = |y| {
        let cells = (0..width).map(|x| buffer[(x, y)].symbol());
        cells.collect::<String>().trim_end().to_owned()
    };
    (0..height).map(row).collect::<Vec<String>>().join("\n")
}

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::from(code));
}

fn types(app: &mut App, text: &str) {
    for character in text.chars() {
        press(app, KeyCode::Char(character));
    }
}

/// What was sent, and to whom.
fn sent(answer: &mut Answer) -> (Target, String) {
    let (screen, draft) = answer.try_recv().expect("it was sent");
    (screen.target(), draft.text)
}

fn to_session(model: &str, effort: &str) -> Target {
    Target::Session {
        model: model.to_owned(),
        effort: Some(effort.to_owned()),
    }
}

/// The row of the list under the cursor.
fn row(app: &mut App) -> String {
    drawn(app, 100, 34);
    let screen = app.handing_off().expect("it is up");
    let at = screen.list.as_ref().expect("the list is up").at;
    let (name, _) = draw::cells_of(screen, at, &Palette::default());
    name.content.into_owned()
}

#[test]
fn the_message_is_in_the_field_and_the_line_that_was_there_comes_back() {
    let going = Going {
        jobs: 1,
        agents: 2,
        ..Going::default()
    };
    let written = HandoffDraft::new(MESSAGE, true);
    let (mut app, mut answer) = up(screen_with(going, To::Session(0), &written));
    let page = drawn(&mut app, 100, 24);
    for said in [
        "\u{21aa} Handoff from \"Refunds for the shop\"  Read it, change it, then send it",
        "2 agents and 1 job still run in that session.",
        "the end of the message is missing",
        "To a new session on Opus 5.6 high",
        "Finish the refund flow in the shop.",
        "Enter Send",
        "Tab Hand off to",
        "Esc Go back",
    ] {
        assert!(page.contains(said), "{said:?} in\n{page}");
    }
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.input.text(), "written before");
    assert!(app.handing_off().is_none());
    assert!(answer.try_recv().is_err(), "nothing was sent");
}

#[test]
fn what_is_sent_is_the_message_as_the_person_left_it() {
    let (mut app, mut answer) = up(screen());
    types(&mut app, "!Please: ");
    press(&mut app, KeyCode::Enter);
    let (to, text) = sent(&mut answer);
    assert_eq!(to, to_session("anthropic/opus-5-6", "high"));
    assert_eq!(text, format!("!Please: {MESSAGE}"));
    assert_eq!(app.input.text(), "written before");
}

/// The `Enter` of a line that was being written when it came up sends nothing, and an empty
/// message is none.
#[test]
fn an_enter_too_early_and_an_empty_message_send_nothing() {
    let (mut app, mut answer) = up(screen());
    app.input.clear();
    press(&mut app, KeyCode::Enter);
    assert!(answer.try_recv().is_err());
    assert!(app.handing_off().is_some());

    let mut app = App::new("a/b".to_owned(), History::at(None));
    let (heard, mut answer) = oneshot::channel();
    let screen = Box::new(screen());
    app.show_modal(Shown::Handoff { screen, heard });
    press(&mut app, KeyCode::Enter);
    assert!(answer.try_recv().is_err());
}

/// The arrows stay in the message: the prompts of before are none of it.
#[test]
fn the_arrows_do_not_leave_the_message() {
    let (mut app, _answer) = up(screen());
    for code in [KeyCode::Up, KeyCode::Down, KeyCode::Down, KeyCode::PageDown] {
        press(&mut app, code);
    }
    for _ in 0..8 {
        press(&mut app, KeyCode::Down);
    }
    let held = |character| KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL);
    app.key(held('o'));
    app.key(held('r'));
    assert_eq!(app.input.text(), MESSAGE);
    assert_eq!(app.input.cursor(), MESSAGE.len());
    assert!(!app.browses());
    app.key(held('c'));
    assert!(app.handing_off().is_none());
    assert!(!app.quit);
}

#[test]
fn the_list_has_everybody_who_can_get_it() {
    let (mut app, _answer) = up(screen());
    press(&mut app, KeyCode::Tab);
    let page = drawn(&mut app, 100, 34);
    let said = [
        "Hand off to",
        "A new session",
        "Opus 5.6",
        "The model of this session",
        "Haiku 5.5",
        "anthropic",
        "gpt-6.2-sol",
        "1 more model",
        "Enter lists them all",
        "An agent, which reports back here",
        "@reviewer",
        "Read only, Haiku 5.5",
        "@builder",
        "A workflow",
        "Build And Review",
        "4 steps, asks for branch",
        "You carry on in the new session. This one stays in /sessions.",
        "[high]",
        "\u{2190}\u{2192} Effort",
        "Enter Choose",
        "Esc Back",
    ];
    let mut rest = page.as_str();
    for said in said {
        let at = rest.find(said);
        let at = at.unwrap_or_else(|| panic!("{said:?} is not next in\n{page}"));
        rest = &rest[at..];
    }
    assert!(!page.contains("Fable"), "it can't call tools");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.input.text(), MESSAGE);
    assert!(app.handing_off().is_some_and(|screen| !screen.lists()));
}

#[test]
fn another_model_and_effort_are_chosen_with_the_arrows() {
    let (mut app, mut answer) = up(screen());
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Left);
    assert!(drawn(&mut app, 100, 34).contains("[low]"));
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Enter);
    let page = drawn(&mut app, 100, 24);
    assert!(
        page.contains("To a new session on Haiku 5.5 medium"),
        "{page}"
    );
    press(&mut app, KeyCode::Enter);
    let (to, _) = sent(&mut answer);
    assert_eq!(to, to_session("anthropic/haiku-5-5", "medium"));
}

#[test]
fn a_model_from_the_whole_list_becomes_a_row() {
    let (mut app, mut answer) = up(screen());
    press(&mut app, KeyCode::Tab);
    for _ in 0..3 {
        press(&mut app, KeyCode::Down);
    }
    assert!(row(&mut app).contains("1 more model"));
    press(&mut app, KeyCode::Enter);
    let page = drawn(&mut app, 100, 34);
    assert!(page.contains("Hand off to a new session on"), "{page}");
    press(&mut app, KeyCode::Char('/'));
    types(&mut app, "sonnet");
    press(&mut app, KeyCode::Enter);
    assert!(app.handing_off().is_some_and(|screen| !screen.lists()));
    press(&mut app, KeyCode::Tab);
    assert_eq!(row(&mut app), "Sonnet 5.6");
    let page = drawn(&mut app, 100, 34);
    assert!(page.contains("\u{25cf} Sonnet 5.6"), "{page}");
    assert!(!page.contains("more model"), "{page}");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Enter);
    let (to, _) = sent(&mut answer);
    assert_eq!(to, to_session("anthropic/sonnet-5-6", "medium"));
}

#[test]
fn an_agent_and_a_workflow_get_it_as_they_take_it() {
    let (mut app, mut answer) = up(screen());
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::End);
    assert_eq!(row(&mut app), "\u{276f} Nightly");
    press(&mut app, KeyCode::Enter);
    let page = drawn(&mut app, 100, 34);
    assert!(page.contains("It has no text input, so it can't take a message."));
    assert!(
        app.handing_off().is_some_and(Screen::lists),
        "it can't be chosen"
    );
    press(&mut app, KeyCode::Up);
    assert!(drawn(&mut app, 100, 34).contains("you say which: from, to."));
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Enter);
    assert!(drawn(&mut app, 100, 24).contains("To \u{276f} Build And Review"));
    press(&mut app, KeyCode::Tab);
    for _ in 0..2 {
        press(&mut app, KeyCode::Char('k'));
    }
    assert!(drawn(&mut app, 100, 34).contains("Reads a change and says what is wrong"));
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Enter);
    let page = drawn(&mut app, 100, 24);
    assert!(
        page.contains("To @reviewer xhigh  reports back here"),
        "{page}"
    );
    press(&mut app, KeyCode::Enter);
    let reviewer = Target::Agent {
        name: "reviewer".to_owned(),
        effort: Some("xhigh".to_owned()),
    };
    assert_eq!(sent(&mut answer).0, reviewer);
}

/// Nothing says what effort an agent would work with, so only one that the person chose is
/// passed on.
#[test]
fn an_agent_keeps_the_effort_of_its_definition() {
    let written = HandoffDraft::new(MESSAGE, false);
    let of = |to| screen_with(Going::default(), to, &written).target();
    let reviewer = Target::Agent {
        name: "reviewer".to_owned(),
        effort: None,
    };
    assert_eq!(of(To::Agent(0)), reviewer);
    let port = Target::Workflow {
        name: "port".to_owned(),
        inputs: vec!["from".to_owned(), "to".to_owned()],
    };
    assert_eq!(of(To::Workflow(1)), port);
}

#[test]
fn a_message_that_was_not_sent_is_there_again_with_the_reason() {
    let (mut app, mut answer) = up(screen());
    types(&mut app, "Now: ");
    press(&mut app, KeyCode::Enter);
    let (screen, draft) = answer.try_recv().expect("it was sent");
    let (mut app, _answer) = up(screen.again(draft, Some("the disk is\nfull".to_owned())));
    let page = drawn(&mut app, 100, 24);
    assert!(page.contains("It was not sent: the disk is full"), "{page}");
    assert!(app.input.text().starts_with("Now: Finish"));
}

#[test]
fn a_click_chooses_as_the_keys_do() {
    let (mut app, _answer) = up(screen());
    press(&mut app, KeyCode::Tab);
    let page = drawn(&mut app, 100, 34);
    let y = page.lines().position(|line| line.contains("@builder"));
    let y = y.expect("a row") as u16;
    let click = |app: &mut App| {
        let Some(Shown::Handoff { .. }) = app.shown() else {
            panic!("it is up");
        };
        let at = crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: 10,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        app.mouse(&at);
        drawn(app, 100, 34)
    };
    click(&mut app);
    assert_eq!(row(&mut app), "@builder");
    let page = click(&mut app);
    assert!(page.contains("To @builder"), "{page}");
}

#[test]
fn the_first_word_names_who_gets_it() {
    let choices = choices_of(ModelOffers::default());
    let named = |args| choices.named(args);
    assert_eq!(named(""), Ok((To::Session(0), "")));
    assert_eq!(
        named(" build the page "),
        Ok((To::Session(0), "build the page"))
    );
    assert_eq!(named("@reviewer  read it"), Ok((To::Agent(0), "read it")));
    assert_eq!(named("/build-and-review"), Ok((To::Workflow(0), "")));
    for words in [
        "@src/main.rs is broken",
        "/etc/hosts is wrong",
        "@ now",
        "/ now",
    ] {
        assert_eq!(named(words), Ok((To::Session(0), words)));
    }
    let refused = |args| named(args).expect_err("nobody has that name");
    assert_eq!(refused("@nobody x"), "there is no agent called nobody");
    assert_eq!(refused("/nothing"), "there is no workflow called nothing");
    assert!(refused("/nightly").contains("no text input"));
}

#[test]
fn the_writer_is_told_who_gets_it() {
    let choices = choices_of(offers());
    assert_eq!(choices.told(To::Session(1)), HandoffTo::NewSession);
    let agent = HandoffTo::Agent {
        name: "builder".to_owned(),
        about: "Builds one part".to_owned(),
    };
    assert_eq!(choices.told(To::Agent(1)), agent);
    let workflow = HandoffTo::Workflow {
        name: "port".to_owned(),
        about: "Ports a file".to_owned(),
    };
    assert_eq!(choices.told(To::Workflow(1)), workflow);
}

/// A provider that could not be asked leaves the session's own model, which still works.
#[test]
fn without_the_models_there_is_the_one_of_the_session() {
    let choices = choices_of(ModelOffers::default());
    assert_eq!(choices.stops().len(), 1 + 2 + 3);
    assert_eq!(choices.models[0].id, "anthropic/opus-5-6");
    assert_eq!(choices.models[0].effort.chosen.as_deref(), Some("high"));
    assert!(choices.models[0].effort.levels.is_empty());
}

#[test]
fn the_lines_that_start_something_hold_the_message_whole() {
    let message = "Say \"hi\" in C:\\x\nand --stop";
    assert_eq!(
        start_workflow("port", "from", message),
        "start port from=\"Say \\\"hi\\\" in C:\\\\x\nand --stop\""
    );
    assert_eq!(
        start_agent("reviewer", Some("low"), message),
        format!("/agents start --agent reviewer --effort low -- {message}")
    );
}

#[test]
#[allow(clippy::single_range_in_vec_init)] // One range of what was typed is meant.
fn what_was_typed_is_counted_in_the_words() {
    let line = "/handoff @reviewer build it now";
    let words = &line[19..];
    assert_eq!(words, "build it now");
    assert_eq!(keyed_in(line, words, &[0..24, 28..31]), [0..5, 9..12]);
    assert_eq!(keyed_in(line, words, &[0..9]), Vec::<Range<usize>>::new());
    assert!(keyed_in(line, "", &[0..31]).is_empty());
}

/// Whatever the size, it draws.
#[test]
fn it_fits_a_small_terminal() {
    for (width, height) in [(100, 30), (40, 12), (24, 8), (10, 5), (3, 3)] {
        let (mut app, _answer) = up(screen());
        drawn(&mut app, width, height);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::End);
        drawn(&mut app, width, height);
    }
}

/// Its model and effort are its own business, so the arrows change nothing.
#[test]
fn a_program_shows_how_it_runs_and_takes_no_effort() {
    let runs = "It runs by its own settings, in your folder.";
    let takes = TakesHandoff::new("Your own Codex, on its plan").with_runs(Some(runs.to_owned()));
    let codex = HelpEntry::new("codex", "Your own Codex")
        .with_handoff(takes)
        .with_group("External Agents");
    let from = from(Going::default());
    let names = ModelNames::default();
    let mut choices = Choices::new(&from, offers(), vec![codex], workflows(), &names);
    let (to, rest) = choices.named("@codex go on").expect("it is there");
    assert_eq!((to, rest), (To::Agent(0), "go on"));
    assert!(choices.effort_of(to).is_none());

    let written = HandoffDraft::new(MESSAGE, false);
    let screen = Screen::new(Arc::new(Keymap::default()), from, choices, to, &written, 24);
    let (mut app, _answer) = up(screen);
    press(&mut app, KeyCode::Tab);
    let shown = drawn(&mut app, 80, 24);
    for said in ["@codex", "Your own Codex, on its plan", runs] {
        assert!(shown.contains(said), "{said}: {shown}");
    }
    assert!(!shown.contains("Effort"), "{shown}");
    let at = |words: &str| shown.find(words).expect("it is listed");
    assert!(at("A workflow") < at("External Agents"));
    assert!(at("External Agents") < at("@codex  "), "{shown}");
}
