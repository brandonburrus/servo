use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::palette::Theme;
use servo_agent_plugin_sdk::protocol::{QuestionLine, QuestionPage, QuestionSection};
use servo_agent_plugin_sdk::{PageField, PagePreview};

use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::{
    BrowserCell, FormField, FormItem, FormLevel, FormSwitch, PageFilled, PageForm, PagePart,
};

use super::*;

fn palette() -> Palette {
    Palette::new(Theme::dark(), true, false)
}

/// A question that a person has read, and where its answer goes.
struct Desk {
    question: Question,
    answer: oneshot::Receiver<PageAnswer>,
    width: u16,
    near: Option<(u16, u16)>,
}

impl Desk {
    fn of(question: PageQuestion) -> Self {
        let (to, answer) = oneshot::channel();
        let mut question = Question::asked(question, to, true);
        question.standing.stand();
        let desk = Self {
            question,
            answer,
            width: 100,
            near: None,
        };
        desk.screen();
        desk
    }

    fn chord(&mut self, modifiers: KeyModifiers, code: KeyCode) -> Said {
        let said = self
            .question
            .key(Keymap::standard(), &KeyEvent::new(code, modifiers));
        self.screen();
        said
    }

    fn press(&mut self, code: KeyCode) -> Said {
        self.chord(KeyModifiers::NONE, code)
    }

    fn types(&mut self, text: &str) {
        for ch in text.chars() {
            self.press(KeyCode::Char(ch));
        }
    }

    fn typed(&self) -> &str {
        &self.question.field.as_ref().expect("a field").line.text
    }

    fn screen(&self) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(self.width, 20)).expect("a buffer");
        terminal
            .draw(|frame| {
                let (area, palette) = (frame.area(), palette());
                draw(
                    frame,
                    area,
                    &self.question,
                    "Permissions",
                    self.near,
                    &palette,
                );
            })
            .expect("the frame renders");
        let buffer = terminal.backend().buffer();
        (0..20)
            .map(|y| (0..self.width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[track_caller]
    fn place(&self, text: &str) -> (u16, u16) {
        let screen = self.screen();
        let found = screen.iter().enumerate().find_map(|(y, row)| {
            let at = row.find(text)?;
            Some((row[..at].chars().count() as u16, y as u16))
        });
        found.unwrap_or_else(|| panic!("{text:?} is not on:\n{}", screen.join("\n")))
    }
}

fn choices() -> Vec<PageChoice> {
    vec![
        PageChoice::new("Refuse it").with_note("No mode allows it".to_owned()),
        PageChoice::new("Ask me first"),
        PageChoice::new("Run it"),
    ]
}

/// Settings with one that is part of another, and values that say what they mean.
fn settings() -> PageForm {
    let level = |label: &str, note: &str| FormLevel::new(label, Role::User, note);
    let levels = vec![
        level("none", "You merge"),
        level("ask", "It asks").with_also("Comments ask too", vec![0]),
    ];
    let switches = vec![
        FormSwitch::new("Fix comments", true),
        FormSwitch::new("Resolve them", true).with_under(Some(0)),
    ];
    PageForm::new(switches).with_levels("Merge", levels, 0)
}

fn form(form: PageForm, width: u16) -> Desk {
    let question = PageQuestion::new("Settings?")
        .with_path(vec!["Follow".to_owned()])
        .with_form(Some(form));
    let mut desk = Desk::of(question);
    desk.width = width;
    desk.screen();
    desk
}

fn with_items() -> PageForm {
    let item = |name: &str, text: &str| {
        FormItem::new(BrowserCell::new(name, Role::Accent), text).with_note("2 min ago".to_owned())
    };
    settings()
        .with_items(vec![item("#1", "the first"), item("#22", "the second")])
        .with_note("For these only".to_owned())
}

#[test]
fn settings_are_changed_and_left_together() {
    let mut desk = form(settings(), 80);
    desk.place("✓ Fix comments");
    desk.place("  ✓ Resolve them");
    desk.place("You merge");
    desk.types(" ");
    desk.place("○ Fix comments");
    desk.place("  ○ Resolve them");
    desk.press(KeyCode::Down);
    desk.types(" ");
    desk.place("Fix comments has to be on for this");
    desk.types("j");
    desk.press(KeyCode::Right);
    desk.place("It asks");
    assert!(!desk.screen().join("\n").contains("Comments ask too"));
    desk.types("j ");
    desk.place("It asks. Comments ask too");
    desk.types("k");
    desk.press(KeyCode::Left);
    desk.place("You merge");
    desk.types(" ");
    assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
    let filled = PageFilled::new(Vec::new(), vec![true, true], 1);
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Filled(filled)));
}

#[test]
fn a_click_changes_a_setting() {
    let mut desk = form(settings(), 80);
    let (x, y) = desk.place("Resolve them");
    desk.question.click(x, y);
    desk.place("  ○ Resolve them");
    let (x, y) = desk.place("ask");
    desk.question.click(x, y);
    desk.place("It asks");
    let (_, y) = desk.place("Merge");
    desk.question.click(60, y);
    desk.place("It asks");
    assert_eq!(desk.question.hints()[0].0, "←→");
    let (x, y) = desk.place("Settings?");
    assert!(matches!(desk.question.click(x, y), Said::Stay));
}

/// With room the settings stand beside what is picked, and without they take its place.
#[test]
fn something_is_picked_with_its_settings() {
    for width in [120, 80] {
        let mut desk = form(with_items(), width);
        let beside = width == 120;
        let shows = |desk: &Desk, text: &str| desk.screen().join("\n").contains(text);
        desk.place("○ #1   the first");
        assert_eq!(shows(&desk, "Fix comments"), beside);
        assert!(matches!(desk.press(KeyCode::Enter), Said::Stay));
        desk.place("Pick at least one");
        desk.press(KeyCode::Up);
        desk.types(" ");
        desk.place("✓ #22  the second");
        desk.place("1 picked");
        desk.press(KeyCode::Tab);
        desk.place("For these only");
        assert_eq!(shows(&desk, "the second"), beside);
        desk.types(" ");
        desk.place("○ Fix comments");
        assert!(
            matches!(desk.press(KeyCode::Esc), Said::Stay),
            "to the list"
        );
        desk.place("the second");
        desk.press(KeyCode::Right);
        desk.press(KeyCode::BackTab);
        assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
        let filled = PageFilled::new(vec![1], vec![false, false], 0);
        assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Filled(filled)));
    }
}

/// Lines to type in: a goal and its limit.
fn lines() -> PageForm {
    PageForm::default().with_fields(vec![
        FormField::new("Goal", "")
            .with_hint("What has to be true".to_owned())
            .with_example("all tests pass".to_owned())
            .with_needed(true),
        FormField::new("Check", "").with_hint("Optional".to_owned()),
        FormField::new("Spend at most", "$5.00"),
    ])
}

#[test]
fn enter_goes_through_the_lines_and_the_last_one_answers() {
    let mut desk = form(lines(), 80);
    desk.place("Goal           › ▏all tests pass");
    desk.place("What has to be true");
    desk.place("Check            none");
    desk.place("Spend at most    $5.00");
    let hints = |desk: &Desk| -> Vec<(String, String)> { desk.question.hints() };
    assert_eq!(
        hints(&desk),
        [("Tab", "Other line"), ("Enter", "Next"), ("Esc", "Back")]
            .map(|(key, verb)| (key.to_owned(), verb.to_owned()))
    );
    // Letters that are keys elsewhere are typed here.
    desk.types("jk x");
    desk.press(KeyCode::Tab);
    desk.place("Optional");
    desk.place("Goal             jk x");
    desk.question.paste("cargo\ntest\n");
    desk.press(KeyCode::Up);
    desk.press(KeyCode::Enter);
    desk.place("› cargo test▏");
    assert!(matches!(
        desk.press(KeyCode::Enter),
        Said::Ask(_) | Said::Stay
    ));
    assert_eq!(hints(&desk)[1].1, "Done");
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('u'));
    desk.types("7");
    assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
    let typed = ["jk x", "cargo test", "7"].map(str::to_owned).to_vec();
    let filled = PageFilled::default().with_typed(typed);
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Filled(filled)));
}

/// It opens on the line that is wrong, and says why under it until something is typed.
#[test]
fn a_line_that_is_wrong_says_so() {
    let question = PageQuestion::new("")
        .with_path(vec!["Goal".to_owned()])
        .with_error(Some("Not a number".to_owned()))
        .with_verb(Some("Start".to_owned()))
        .with_form(Some(lines().with_field(2)));
    let mut desk = Desk::of(question);
    let (_, wrong) = desk.place("Not a number");
    assert_eq!(wrong, desk.place("› $5.00▏").1 + 1);
    assert_eq!(desk.question.hints()[1].1, "Start");
    desk.types("0");
    assert!(!desk.screen().join("\n").contains("Not a number"));
    let (x, y) = desk.place("needed");
    desk.question.click(x, y);
    desk.place("all tests pass");
}

#[test]
fn a_form_draws_at_every_size() {
    for width in [1, 5, 12, 20, 40, 95, 96, 200] {
        for of in [settings(), with_items(), lines(), PageForm::default()] {
            let mut desk = form(of, width);
            desk.press(KeyCode::Tab);
            desk.press(KeyCode::Down);
            desk.press(KeyCode::Right);
        }
    }
}

/// A list without a title is as small as its words, and stands under its row, or over it
/// at the foot of the screen.
#[test]
fn a_small_list_stands_beside_its_row() {
    let mut desk = Desk::of(PageQuestion::new("").with_choices(choices()).with_start(1));
    desk.near = Some((4, 3));
    assert_eq!(desk.place("╭"), (6, 4));
    desk.near = Some((4, 18));
    assert_eq!(desk.place("╰"), (6, 17));
    desk.near = Some((98, 3));
    assert!(desk.place("╮").0 < 100);
    assert_eq!(
        desk.question.hints(),
        [("↑↓", "Move"), ("Enter", "Choose"), ("Esc", "Cancel")]
            .map(|(key, verb)| (key.to_owned(), verb.to_owned()))
    );
    desk.types("jj");
    assert_eq!(desk.question.on, Some(0), "from one end to the other");
    desk.types("k");
    assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Chosen(2)));
    assert!(desk.question.is_answered());
    assert!(matches!(desk.press(KeyCode::Enter), Said::Stay));
}

#[test]
fn a_click_on_a_choice_takes_it() {
    let question = PageQuestion::new("What then?").with_choices(choices());
    let mut desk = Desk::of(question);
    let (x, y) = desk.place("What then?");
    assert!(matches!(desk.question.click(x, y), Said::Stay));
    let (x, y) = desk.place("Ask me first");
    assert!(matches!(desk.question.click(x, y), Said::Done));
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Chosen(1)));
    assert!(matches!(desk.question.click(x, y), Said::Stay));
}

/// A step has the whole page: the way to it, what is asked, and why the last answer was
/// not taken.
#[test]
fn a_step_shows_the_way_to_it() {
    let path = ["Permissions", "Rules", "Add a rule"].map(str::to_owned);
    let question = PageQuestion::new("Which command?")
        .with_path(path.to_vec())
        .with_text(vec![PagePart::note("It covers what comes after it")])
        .with_field(Some(
            PageField::new("").with_hint("npm run deploy".to_owned()),
        ))
        .with_error(Some("Say what the rule is about".to_owned()))
        .with_verb(Some("Next".to_owned()));
    let mut desk = Desk::of(question);
    for shown in [
        "Permissions › Rules › Add a rule",
        "Which command?",
        "It covers what comes after it",
        "npm run deploy",
        "Say what the rule is about",
    ] {
        desk.place(shown);
    }
    assert_eq!(desk.place("╰").1, 19);
    let hints = desk.question.hints();
    assert_eq!(hints[0], ("Enter".to_owned(), "Next".to_owned()));
    assert_eq!(hints[1], ("Esc".to_owned(), "Back".to_owned()));
    desk.types("a");
    let screen = desk.screen().join("\n");
    assert!(!screen.contains("Say what"), "it is being put right");
    assert!(matches!(desk.press(KeyCode::Esc), Said::Done));
    assert!(desk.answer.try_recv().is_err(), "they went back");
}

#[test]
fn a_line_is_edited_as_lines_are() {
    let field = PageField::new("git push");
    let mut desk = Desk::of(PageQuestion::new("Which?").with_field(Some(field)));
    desk.place("› git push▏");
    desk.press(KeyCode::Left);
    desk.press(KeyCode::Backspace);
    desk.press(KeyCode::Delete);
    assert_eq!(desk.typed(), "git pu");
    desk.press(KeyCode::Home);
    desk.types("é");
    desk.press(KeyCode::Right);
    desk.types("x");
    assert_eq!(desk.typed(), "égxit pu");
    desk.press(KeyCode::End);
    desk.press(KeyCode::Right);
    let ctrl = KeyModifiers::CONTROL;
    desk.chord(ctrl, KeyCode::Char('w'));
    assert_eq!(desk.typed(), "égxit ");
    desk.chord(ctrl, KeyCode::Char('w'));
    assert_eq!(desk.typed(), "");
    desk.question.paste("one two\n");
    desk.chord(ctrl, KeyCode::Char('a'));
    desk.chord(ctrl, KeyCode::Char('e'));
    desk.chord(ctrl, KeyCode::Char('u'));
    desk.press(KeyCode::Backspace);
    desk.press(KeyCode::Delete);
    assert_eq!(desk.typed(), "");
    desk.types(&"wide ".repeat(40));
    desk.types("end");
    desk.place("end▏");
    desk.press(KeyCode::Home);
    desk.place("› ▏wide");
    desk.press(KeyCode::Enter);
    let typed = desk.answer.try_recv();
    assert!(matches!(typed, Ok(PageAnswer::Typed(text)) if text.ends_with("end")));
}

#[test]
fn a_secret_is_not_shown() {
    let field = PageField::new("").with_secret(true);
    let mut desk = Desk::of(PageQuestion::new("Key?").with_field(Some(field)));
    desk.types("sk-1");
    desk.place("••••▏");
    assert!(!desk.screen().join("\n").contains("sk-1"));
}

/// The choices under a field answer too, and a letter goes back to the field.
#[test]
fn a_field_and_choices_answer_either_way() {
    let question = PageQuestion::new("Where?")
        .with_field(Some(PageField::new("here")))
        .with_choices(choices());
    let mut desk = Desk::of(question);
    desk.press(KeyCode::Down);
    assert_eq!(desk.question.on, Some(0));
    desk.types("j");
    assert_eq!(desk.typed(), "herej");
    assert_eq!(desk.question.on, None);
    desk.press(KeyCode::Up);
    desk.press(KeyCode::Enter);
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Chosen(2)));
}

/// What is typed is previewed one text at a time, and the last of them is what is asked
/// once an answer is there.
#[test]
fn a_preview_follows_what_is_typed() {
    let preview = PagePreview::new(|text: &str| vec![PagePart::text(format!("{text} would run"))]);
    let field = PageField::new("a").with_preview(Some(preview));
    let mut desk = Desk::of(PageQuestion::new("Check").with_field(Some(field)));
    let asked = |asks: Vec<Ask>| match asks.as_slice() {
        [Ask::Preview(preview, text)] => (text.clone(), preview.read(text)),
        other => panic!("{other:?}"),
    };
    let (text, says) = asked(desk.question.wants());
    assert!(matches!(desk.press(KeyCode::Char('b')), Said::Ask(asks) if asks.is_empty()));
    let next = desk.question.previewed(text, Read::of(says));
    desk.place("a would run");
    let (text, says) = asked(next);
    assert!(desk.question.previewed(text, Read::of(says)).is_empty());
    desk.place("ab would run");
}

/// More than fits scrolls, with what `Enter` takes in view to begin with.
#[test]
fn a_long_question_scrolls() {
    let many = (0..40).map(|n| PageChoice::new(format!("choice {n}.")));
    let question = PageQuestion::new("Which?")
        .with_choices(many.collect())
        .with_start(30);
    let mut desk = Desk::of(question);
    desk.place("choice 30.");
    desk.place("of 40");
    desk.chord(KeyModifiers::CONTROL, KeyCode::Home);
    desk.place("choice 0.");
    desk.question.scroll_by(true, 3);
    desk.place("choice 3.");
    desk.press(KeyCode::Down);
    desk.place("choice 31.");
}

/// A key that was typed before the question was there does not answer it. One that comes
/// by itself also has to have stood for a while.
#[test]
fn what_was_typed_before_answers_nothing() {
    let (to, mut answer) = oneshot::channel();
    let asked = PageQuestion::new("Sure?").with_choices(choices());
    let mut question = Question::asked(asked, to, false);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    question.key(Keymap::standard(), &enter);
    question.standing.drawn();
    question.standing.caught_up();
    question.key(Keymap::standard(), &enter);
    assert!(!question.is_answered());
    assert!(question.paste("text").is_empty());
    question.standing.stand();
    question.key(Keymap::standard(), &enter);
    assert_eq!(answer.try_recv(), Ok(PageAnswer::Chosen(0)));
}

#[test]
fn every_size_draws() {
    for width in [1, 5, 12, 20, 40, 100] {
        for path in [
            vec![],
            vec!["Permissions".to_owned(), "Add a rule".to_owned()],
        ] {
            for title in ["", "What should happen to this one?"] {
                let question = PageQuestion::new(title)
                    .with_path(path.clone())
                    .with_text(vec![PagePart::text("words ".repeat(90))])
                    .with_field(Some(PageField::new("wide ".repeat(9))))
                    .with_choices(choices());
                let mut desk = Desk::of(question);
                desk.width = width;
                desk.near = Some((width.saturating_sub(1), 19));
                desk.press(KeyCode::Down);
            }
        }
    }
}

/// A question with a page to read is that page, which is answered once it was read.
#[test]
fn a_page_is_read_before_it_is_answered() {
    let lines = (0..40).map(|n| QuestionLine::text(format!("line {n}")));
    let sections = vec![QuestionSection::new("Task", lines.collect())];
    let path = vec!["Proposed change".to_owned(), "news".to_owned()];
    let page = QuestionPage::new(path, "Say what needs me", sections);
    let choices = ["Save and turn on", "No"].map(PageChoice::new);
    let question = PageQuestion::new("Turn it on?")
        .with_choices(choices.to_vec())
        .with_page(Some(Box::new(page)));

    let mut desk = Desk::of(question.clone());
    desk.place("Read to the end first");
    let hints = desk.question.hints();
    assert!(
        hints.contains(&("Esc".to_owned(), "Decline".to_owned())),
        "{hints:?}"
    );
    let (x, y) = desk.place("Save and turn on");
    assert!(matches!(desk.question.click(x, y), Said::Stay));
    desk.press(KeyCode::Left);
    assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Chosen(1)));

    let mut desk = Desk::of(question.clone());
    desk.press(KeyCode::End);
    desk.place("line 39");
    desk.press(KeyCode::Left);
    assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Chosen(0)));

    let mut desk = Desk::of(question);
    desk.question.scroll_by(true, 100);
    desk.place("line 39");

    // It says yes to what somebody else wrote, so a click marks the answer and takes none.
    let (x, y) = desk.place("Save and turn on");
    for _ in 0..3 {
        assert!(matches!(desk.question.click(x, y), Said::Stay));
    }
    assert!(desk.question.consents());
    assert!(!desk.question.is_answered());
    assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Chosen(0)));
}

/// In the list of what can be done, a click takes an action but for one that its key alone
/// does.
#[test]
fn a_click_in_the_list_only_marks_what_takes_its_key() {
    let install = PageAction::new("install", None, "Install").with_key_only(true);
    let look = PageAction::new("look", None, "Changes");
    let menu = || {
        let act = |action: &PageAction| PageAct::new(&action.id, Vec::new());
        let mut desk = Desk::of(PageQuestion::new(""));
        desk.question = Question::menu(vec![(&look, act(&look)), (&install, act(&install))]);
        desk.question.standing.stand();
        desk
    };

    let mut desk = menu();
    assert!(!desk.question.consents());
    let (x, y) = desk.place("Install");
    assert!(matches!(desk.question.click(x, y), Said::Stay));
    assert!(matches!(desk.question.click(x, y), Said::Stay));
    assert!(desk.question.consents(), "its Enter takes no click either");
    let Said::Act(act) = desk.press(KeyCode::Enter) else {
        panic!("Enter takes what is marked");
    };
    assert_eq!(act.action, "install");

    let mut desk = menu();
    let (x, y) = desk.place("Changes");
    assert!(matches!(desk.question.click(x, y), Said::Act(_)));
}

/// The code of a sign-in, with a way to the page and out.
fn with_a_code() -> PageQuestion {
    let url = "https://github.com/login/device".to_owned();
    PageQuestion::new("Sign in")
        .with_text(vec![PagePart::spans(vec![
            PromptAdornmentSpan::new("Enter it on ", Role::Prose),
            PromptAdornmentSpan::new("github.com", Role::Accent).with_link(Some(url.clone())),
        ])])
        .with_code(Some(
            PageCode::new("WDJB-MJHT").with_under(vec![PagePart::note("Only this one.")]),
        ))
        .with_choices(vec![
            PageChoice::new("Open the page").with_opens(Some(url)),
            PageChoice::new("Cancel"),
        ])
        .with_waits(vec![
            PromptAdornmentSpan::new("*", Role::Accent).with_turning(true),
            PromptAdornmentSpan::new(" Waiting", Role::Dim),
        ])
}

#[test]
fn a_code_is_copied_as_it_is_shown_and_again_on_a_click() {
    let copy = || Ask::Copy("WDJB-MJHT".to_owned());
    let mut desk = Desk::of(with_a_code());
    desk.place("Enter it on github.com");
    assert!(!desk.screen().concat().contains("Copied"));
    assert_eq!(desk.question.wants(), [copy()]);
    assert_eq!(desk.question.wants(), [], "once");
    desk.question.copied(Ok(Copied::Tool("pbcopy")));
    desk.place("WDJB-MJHT   ✓ Copied to your clipboard");
    desk.place("Only this one.");
    desk.place("Waiting");
    assert!(!desk.question.code.as_ref().expect("a code").is_lit());

    let (x, y) = desk.place("WDJB");
    let Said::Ask(asks) = desk.question.click(x, y) else {
        panic!("a click copies");
    };
    assert_eq!(asks, [copy()]);
    desk.question.copied(Ok(Copied::Tool("pbcopy")));
    assert!(desk.question.code.as_ref().expect("a code").is_lit());
    assert!(desk.question.turn(1), "its sign turns");
    assert!(matches!(desk.question.click(x, y + 1), Said::Stay));

    desk.question.copied(Ok(Copied::Terminal));
    desk.place("if your terminal allows it");
    desk.question.copied(Err("no".to_owned()));
    desk.place("Type it in");
}

/// The page opens beside the question, which waits on.
#[test]
fn a_choice_that_opens_a_page_does_not_answer() {
    let mut desk = Desk::of(with_a_code());
    desk.question.wants();
    let Said::Ask(asks) = desk.press(KeyCode::Enter) else {
        panic!("it opens");
    };
    let url = "https://github.com/login/device".to_owned();
    assert_eq!(asks, [Ask::Copy("WDJB-MJHT".to_owned()), Ask::Open(url)]);
    assert!(!desk.question.is_answered());
    desk.question.unopened("No browser here");
    desk.place("No browser here");
    desk.press(KeyCode::Down);
    assert!(matches!(desk.press(KeyCode::Enter), Said::Done));
    assert_eq!(desk.answer.try_recv(), Ok(PageAnswer::Chosen(1)));
}

#[test]
fn what_a_question_waits_for_is_gone_with_its_answer() {
    let mut desk = Desk::of(with_a_code());
    assert!(desk.question.turn(1));
    desk.press(KeyCode::Esc);
    assert!(!desk.question.turn(2));
    let mut still = Desk::of(PageQuestion::new("Sure?").with_choices(choices()));
    assert!(!still.question.turn(1));
}
