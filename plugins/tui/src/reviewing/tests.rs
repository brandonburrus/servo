use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use servo_agent_plugin_sdk::palette::{Palette, Theme};
use servo_agent_plugin_sdk::protocol::{PlanItem, PlanTask, ReviewTab, TaskChange, TaskState};

use super::*;

fn task(words: &str, state: TaskState) -> PlanTask {
    PlanTask::new("1", words, state)
}

fn tasks() -> Vec<PlanItem> {
    use TaskState::{Done, Dropped, Failed, Open, Waiting};
    let any = PlanItem::AnyOrder {
        tasks: vec![
            task("Write the schema in `src/store/schema.sql`", Done),
            task("Create 2,000 sample sessions", Done),
        ],
    };
    let twice = PlanItem::Task(task("Add a migration that can run twice", Done));
    let differ = task("Report when the two differ", Failed)
        .with_why(Some("12 of 2,000 sessions differ".to_owned()));
    let both = task("Write sessions to **both** stores", Failed).with_below(vec![
        PlanItem::Task(task("Write to SQLite after the JSON file", Done)),
        PlanItem::Task(differ),
    ]);
    let read = task("Read from SQLite", Waiting).with_why(Some("waits for your word".to_owned()));
    vec![
        PlanItem::Task(task("Add the store", Done).with_below(vec![any, twice])),
        PlanItem::Task(both),
        PlanItem::Task(read),
        PlanItem::Task(task("1. Remove the old files", Dropped)),
        PlanItem::Task(task("Tell the docs", Open).with_change(Some(TaskChange::New))),
    ]
}

fn tabs() -> Vec<ReviewTab> {
    let lines: Vec<String> = (1..=40).map(|at| format!("- point {at}")).collect();
    let text = format!(
        "Sessions are slow. See timings.md.\n\n![start](startup.png)\n\n{}",
        lines.join("\n")
    );
    let picture = ReviewPart::Picture {
        name: "startup.png".to_owned(),
        path: "/plans/1/startup.png".into(),
        width: 640,
        height: 480,
        bytes: 84_000,
    };
    vec![
        ReviewTab::new(
            "Plan",
            vec![
                ReviewPart::markdown("# Keep sessions in SQLite"),
                ReviewPart::Rule,
                ReviewPart::markdown(text),
            ],
        ),
        ReviewTab::new("Tasks", vec![ReviewPart::Tasks { tasks: tasks() }])
            .with_note("3 of 7,".to_owned())
            .with_warns("1 failed".to_owned()),
        ReviewTab::new("startup.png", vec![picture]),
        ReviewTab::new("timings.md", vec![ReviewPart::markdown("It took 2 s.")]),
    ]
}

fn answers() -> Vec<ReviewChoice> {
    let model = ReviewField::new("model", "Model", "same")
        .with_choices(vec!["same".to_owned(), "small".to_owned()]);
    let fields = vec![
        ReviewField::new("check", "Check", "").with_hint("make test".to_owned()),
        ReviewField::new("cost", "Cost", "5.00"),
    ];
    vec![
        ReviewChoice::new("approve", "Approve", "Servo starts.")
            .once_noted("Approve with notes", "Servo reads your notes, then starts."),
        ReviewChoice::new("hand", "Hand off", "A new session starts with {model}.")
            .with_more(Some(ReviewMore::new("Model", "Hand off", "", vec![model]))),
        ReviewChoice::new("goal", "Run as a goal", "It ends at ${cost}.").with_more(Some(
            ReviewMore::new("Check and limits", "Run as a goal", "", fields),
        )),
        ReviewChoice::new(
            "back",
            "Send back with notes",
            "Write in the notes what to change.",
        )
        .with_needs_notes(true),
    ]
}

fn asked() -> Review {
    let review = QuestionReview::new(tabs(), "Type while you read.")
        .with_wanted("What should change?".to_owned())
        .with_answers(answers());
    Review::new(
        vec!["Plan".into(), "Keep sessions in SQLite".into()],
        review,
    )
}

fn screen(review: &Review, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let palette = Palette::new(Theme::dark(), true, false);
    terminal
        .draw(|frame| {
            if let Some(caret) = draw(frame, frame.area(), review, &palette) {
                frame.buffer_mut()[caret].set_symbol("█");
            }
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let rows = (0..height).map(|y| {
        let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
        row.trim_end().to_owned()
    });
    rows.collect::<Vec<_>>().join("\n")
}

fn press(review: &mut Review, code: KeyCode) -> Came {
    let came = review.key(Keymap::standard(), &KeyEvent::from(code), true);
    screen(review, 80, 24);
    came
}

fn write(review: &mut Review, text: &str) {
    for letter in text.chars() {
        assert_eq!(press(review, KeyCode::Char(letter)), Came::Stay);
    }
}

fn hints(review: &Review) -> String {
    let hints = review.hints().into_iter().map(|(keys, verb)| match keys {
        Keys::Fixed(keys) | Keys::Of(_, keys) => format!("{keys} {verb}"),
    });
    hints.collect::<Vec<_>>().join("  ")
}

#[test]
fn tasks_are_joined_by_lines_and_framed_where_the_order_is_free() {
    let mut review = asked();
    press(&mut review, KeyCode::Tab);
    insta::assert_snapshot!(screen(&review, 80, 40));
}

#[test]
fn the_plan_is_read_with_the_notes_under_it() {
    let mut review = asked();
    insta::assert_snapshot!(screen(&review, 80, 24));
    write(&mut review, "keep the old files n");
    press(&mut review, KeyCode::Down);
    insta::assert_snapshot!(format!("{}\n{}", screen(&review, 80, 24), hints(&review)));
}

#[test]
fn nothing_is_picked_for_notes_that_were_written() {
    let mut review = asked();
    write(&mut review, "not so fast");
    press(&mut review, KeyCode::Enter);
    insta::assert_snapshot!(format!("{}\n{}", screen(&review, 80, 24), hints(&review)));
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Stay);
    press(&mut review, KeyCode::Down);
    let approved = ReviewReply::new("approve", "not so fast");
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Answered(approved));
}

#[test]
fn an_answer_without_notes_is_the_first_one() {
    let mut review = asked();
    let enter = KeyEvent::from(KeyCode::Enter);
    let early = review.key(Keymap::standard(), &enter, false);
    assert_eq!(early, Came::Stay);
    assert!(matches!(review.stage, Stage::Notes), "it was not seen yet");
    press(&mut review, KeyCode::Enter);
    // Notes that come after all are no approval.
    press(&mut review, KeyCode::Char('n'));
    write(&mut review, "but slowly");
    press(&mut review, KeyCode::Enter);
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Stay);
    press(&mut review, KeyCode::Char('k'));
    press(&mut review, KeyCode::Char('j'));
    let back = ReviewReply::new("back", "but slowly");
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Answered(back));
}

#[test]
fn sending_back_asks_for_what_to_change() {
    let mut review = asked();
    press(&mut review, KeyCode::Enter);
    for _ in 0..3 {
        press(&mut review, KeyCode::Down);
    }
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Stay);
    insta::assert_snapshot!(format!("{}\n{}", screen(&review, 80, 24), hints(&review)));
    write(&mut review, "smaller steps");
    press(&mut review, KeyCode::Enter);
    let back = ReviewReply::new("back", "smaller steps");
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Answered(back));
}

#[test]
fn what_is_given_first_goes_along_with_its_answer() {
    let mut review = asked();
    press(&mut review, KeyCode::Enter);
    press(&mut review, KeyCode::Down);
    press(&mut review, KeyCode::Tab);
    press(&mut review, KeyCode::Down);
    assert_eq!(hints(&review), "↑↓ Move  Enter Choose  Esc Back");
    press(&mut review, KeyCode::Enter);
    assert!(screen(&review, 80, 24).contains("starts with small."));
    press(&mut review, KeyCode::Down);
    press(&mut review, KeyCode::Tab);
    write(&mut review, "make");
    press(&mut review, KeyCode::Tab);
    insta::assert_snapshot!(format!("{}\n{}", screen(&review, 80, 24), hints(&review)));
    press(&mut review, KeyCode::Enter);
    let given = vec![("check".to_owned(), "make".to_owned())];
    let goal = ReviewReply::new("goal", "").with_given(given);
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Answered(goal));
}

#[test]
fn closing_it_keeps_the_notes_and_each_part_its_place() {
    let mut review = asked();
    screen(&review, 80, 24);
    for _ in 0..5 {
        press(&mut review, KeyCode::Down);
    }
    press(&mut review, KeyCode::Tab);
    assert_eq!(review.scrolls[1].get(), 0);
    press(&mut review, KeyCode::BackTab);
    assert_eq!(review.scrolls[0].get(), 5);
    review.paste(&"line\n".repeat(30));
    let Came::Later(reply) = press(&mut review, KeyCode::Esc) else {
        panic!("it is closed");
    };
    assert_eq!(reply.answer, None);
    assert_eq!(reply.notes, "line\n".repeat(30));
}

#[test]
fn a_page_sends_the_notes_and_goes_on() {
    let running = |hint: &str| QuestionReview::new(tabs(), hint).with_start(1);
    let mut review = Review::new(vec!["Plan".into()], running("Type what to change."));
    assert_eq!(press(&mut review, KeyCode::Enter), Came::Stay);
    write(&mut review, "skip the docs");
    let sent = Came::Sent("skip the docs".to_owned());
    assert_eq!(press(&mut review, KeyCode::Enter), sent);
    assert!(review.notes().is_empty());
    review.tell("It was not sent");
    assert_eq!(review.notes(), "skip the docs", "they are not lost");
    write(&mut review, "!");
    press(&mut review, KeyCode::BackTab);
    review.show(vec!["Plan".into()], running("Sent."));
    assert_eq!((review.tab, &*review.notes()), (0, "skip the docs!"));
}

#[test]
fn a_file_opens_from_its_name() {
    let mut review = asked();
    let drawn = screen(&review, 80, 24);
    let row = drawn
        .lines()
        .position(|line| line.contains("See timings.md"));
    let row = row.expect("the link is on screen");
    let line = drawn.lines().nth(row).unwrap_or_default();
    let column = line.split("timings.md").next().unwrap_or_default().chars();
    review.click(column.count() as u16 + 1, row as u16);
    assert_eq!(review.tab, 3);
    // A picture that can't be shown is opened by another program.
    press(&mut review, KeyCode::BackTab);
    let open = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
    let came = review.key(Keymap::standard(), &open, true);
    assert_eq!(came, Came::Open("/plans/1/startup.png".into()));
    assert!(screen(&review, 80, 24).contains("startup.png  640 × 480  83 KB"));
}

#[test]
fn neither_the_title_nor_a_tab_is_said_again_at_the_start() {
    let label = |text: &str| ReviewPart::Label {
        text: text.to_owned(),
        note: "3 of 7,".to_owned(),
        warns: "1 failed".to_owned(),
    };
    let mut tabs = tabs();
    tabs[0]
        .parts
        .splice(1..1, [label("Tasks"), label("Left out")]);
    let review = QuestionReview::new(tabs, "Type while you read.");
    let title = vec!["Keep sessions in SQLite".to_owned()];
    let drawn = screen(&Review::new(title, review), 80, 24);
    for once in ["Keep sessions in SQLite", "Tasks 3 of 7", "Left out 3 of 7"] {
        assert_eq!(drawn.matches(once).count(), 1, "{once}: {drawn}");
    }
}

#[test]
fn a_window_too_small_for_all_tabs_keeps_the_one_on_screen() {
    let mut review = asked();
    for wanted in [
        "Plan",
        "Tasks 3 of 7, 1 failed",
        "startup.png",
        "timings.md",
    ] {
        let drawn = screen(&review, 40, 12);
        let bar = drawn.lines().nth(1).unwrap_or_default();
        assert!(bar.contains(wanted), "{wanted}: {bar}");
        press(&mut review, KeyCode::Tab);
    }
    assert!(screen(&review, 20, 5).starts_with("Make the window"));
}

#[test]
fn only_what_is_done_is_struck_through() {
    let palette = Palette::new(Theme::dark(), true, false);
    let struck: Vec<String> = tasks::rows(&tasks(), 80, &palette)
        .iter()
        .map(|row| {
            row.iter()
                .filter(|span| span.style.add_modifier.contains(Modifier::CROSSED_OUT))
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .filter(|row| !row.is_empty())
        .collect();
    assert_eq!(
        struck,
        [
            "Add the store",
            "Write the schema in src/store/schema.sql",
            "Create 2,000 sample sessions",
            "Add a migration that can run twice",
            "Write to SQLite after the JSON file",
        ]
    );
}
