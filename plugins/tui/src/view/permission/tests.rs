use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use servo_agent_plugin_sdk::{
    AssistantBlock, CommittedPayload, FinishReason, PermissionAccess, PermissionAnswer,
    PermissionCause, PermissionId, PermissionItem, PermissionVerdict, ToolCall, Usage,
};

use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::protocol::{WorkflowGiven, WorkflowStart};

use crate::app::permission::tests::{
    Asking, app, choose, command, drawn, event, guarded, manual, press, remembering, settle,
    standing, three_parts, type_in,
};
use crate::app::{Action, App};
use crate::palette_style::PaletteStyle;
use crossterm::event::KeyCode;

fn buffer(app: &App, width: u16, height: u16) -> (Buffer, ratatui::layout::Position) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| {
            crate::view::draw(frame, &crate::view::View::from(app));
        })
        .expect("draw");
    let caret = terminal.get_cursor_position().expect("a caret");
    (terminal.backend().buffer().clone(), caret)
}

/// The words drawn underlined, which is how the box marks what raised a question.
fn underlined(app: &App) -> String {
    let (buffer, _) = buffer(app, 100, 24);
    buffer
        .content()
        .iter()
        .filter(|cell| cell.modifier.contains(Modifier::UNDERLINED))
        .map(|cell| cell.symbol())
        .collect()
}

/// What the rows with the selected fill say, without the edge.
fn filled(app: &App, width: u16, height: u16) -> Vec<String> {
    let (buffer, _) = buffer(app, width, height);
    let fill = app.palette.style(Role::Selected);
    let rows = buffer.content().chunks(width.into());
    rows.map(|row| {
        let marked = |cell: &&ratatui::buffer::Cell| match fill.bg {
            Some(bg) => cell.bg == bg,
            None => cell.modifier.contains(Modifier::REVERSED),
        };
        let said: String = row
            .iter()
            .filter(marked)
            .map(|cell| cell.symbol())
            .collect();
        said.trim_matches(['│', ' ']).to_owned()
    })
    .filter(|row| !row.is_empty())
    .collect()
}

/// The rows of the box, borders included.
fn boxed(screen: &str) -> String {
    screen
        .lines()
        .filter_map(|row| row.strip_prefix(' '))
        .filter(|row| row.starts_with(['╭', '│', '╰']))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether the end of what is asked about has been on screen.
fn whole(app: &App) -> bool {
    app.permissions.front().expect("a box").read().whole
}

fn entry() -> PermissionCause {
    PermissionCause::entry("git push", Some("/work/.servo.json".to_owned()))
}

#[test]
fn the_whole_line_is_shown_with_the_part_that_raised_it_marked() {
    let line = "cd x && git push origin main";
    let mut app = standing(Asking::about(
        line,
        vec![command("git push origin main", "git push", entry()).at(8, 28)],
    ));
    assert_eq!(underlined(&app), "git push origin main");
    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("Waiting for you to allow a command"),
        "{screen}"
    );
    assert!(
        screen.contains("↑↓ Move  Enter Choose  Tab Reason  Esc Decline"),
        "{screen}"
    );
    insta::assert_snapshot!(boxed(&screen));
}

/// A part that is not in the line as written is named beside it, and so is every
/// file, with what would be done to it.
#[test]
fn each_part_is_named_with_what_asked_about_it() {
    let mut hidden = command("git push $X", "git push", entry());
    hidden.words[2] = None;
    let mut app = standing(Asking::about(
        "bash -c \"git push $X\" && touch migrations/1.sql",
        vec![
            hidden,
            command("touch migrations/1.sql", "touch", manual()).at(25, 47),
            guarded("/work/migrations/1.sql", PermissionAccess::Write),
            guarded("/work/key.pem", PermissionAccess::Read),
        ],
    ));
    assert_eq!(underlined(&app), "touch migrations/1.sql");
    let screen = drawn(&mut app, 110, 30);
    for said in [
        "- git push … · asked by the entry \"git push\" in /work/.servo.json",
        "- touch migrations/1.sql · asked by permission mode manual",
        "- writing /work/migrations/1.sql · asked by the entry \"migrations/**\"",
        "- reading /work/key.pem",
    ] {
        assert!(screen.contains(said), "{said}: {screen}");
    }
}

#[test]
fn a_rerun_says_the_command_already_ran() {
    let mut app = standing(Asking {
        rerun: true,
        ..Asking::about(
            "./migrate.sh",
            vec![guarded("/work/migrations/1.sql", PermissionAccess::Write)],
        )
    });
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("Run this command again?"), "{screen}");
    assert!(screen.contains("It already ran once"), "{screen}");
    assert!(screen.contains("happens twice"), "{screen}");
    insta::assert_snapshot!(boxed(&screen));
}

#[test]
fn a_line_nobody_could_read_says_why() {
    let mut app = standing(Asking {
        unreadable: Some("the command's name is a variable"),
        ..Asking::about("$X push", Vec::new())
    });
    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("It could not be read: the command's name is a variable"),
        "{screen}"
    );
    assert!(!screen.contains("This session"), "{screen}");
}

#[test]
fn two_globs_with_one_edited_until_it_misses() {
    let mut app = standing(three_parts());
    remembering(&mut app, 3);
    press(&mut app, KeyCode::Down);
    type_in(&mut app, " a");
    insta::assert_snapshot!(boxed(&drawn(&mut app, 80, 24)));
}

/// What the line holds can neither act on the terminal, nor hide, nor turn the words
/// around it, and the mark stays on the part it was about.
#[test]
fn a_hostile_line_is_spelled_out_and_still_marked() {
    let lead = "echo \u{1b}[2J\u{202e}\u{200b}\u{a0}\r\t; ";
    let line = format!("{lead}git push\u{7}\u{feff}");
    let start = lead.len();
    let mut app = standing(Asking::about(
        &line,
        vec![
            command("git push\u{7}\u{feff}", "git push", manual()).at(start, line.len()),
            command("echo", "echo", manual()).at(0, 4),
        ],
    ));
    let screen = drawn(&mut app, 100, 24);
    assert!(
        screen.contains("echo \\u{1b}[2J\\u{202e}\\u{200b}\\u{a0}\\r\\t; git push\\u{7}\\u{feff}"),
        "{screen}"
    );
    assert!(
        !screen.contains(['\u{1b}', '\u{202e}', '\u{200b}', '\u{a0}', '\u{feff}']),
        "{screen:?}"
    );
    assert_eq!(underlined(&app), "echogit push\\u{7}\\u{feff}");
}

/// Everything else the event carries is spelled out as well, and a glob that holds
/// something nobody could see is not one to remember.
#[test]
fn a_hostile_name_entry_or_reason_is_spelled_out() {
    let item = PermissionItem::command(
        vec![Some("ev\u{1b}il".to_owned())],
        PermissionVerdict::Ask,
        PermissionCause::entry("ev\u{202e}il", Some("/w/\u{7}.json".to_owned())),
    )
    .suggesting("ev\u{202e}il");
    let mut app = standing(Asking::about("x", vec![item]));
    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("- ev\\u{1b}il · asked by the entry \"ev\\u{202e}il\" in /w/\\u{7}.json"),
        "{screen}"
    );
    assert!(!screen.contains("This session"), "{screen}");

    let mut app = standing(Asking {
        unreadable: Some("bad \u{1b}[31m quote"),
        ..Asking::about("x", Vec::new())
    });
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("bad \\u{1b}[31m quote"), "{screen}");
}

/// A line made to look like the box is still drawn as the line: every row of it
/// starts under the label.
#[test]
fn a_line_that_imitates_the_box_is_indented_under_its_label() {
    let mut app = standing(Asking::about(
        "true\n\n- ls · asked by nobody\n› Once\nmake x",
        vec![command("make x", "make", manual())],
    ));
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("│          › Once"), "{screen}");
    assert!(
        screen.contains("│          - ls · asked by nobody"),
        "{screen}"
    );
    assert_eq!(filled(&app, 80, 24), ["No"], "{screen}");

    // With no room for the label the line still starts further in than the answers.
    let screen = drawn(&mut app, 24, 24);
    assert!(screen.contains("│ $ true"), "{screen}");
    assert!(screen.contains("│   › Once"), "{screen}");
    assert_eq!(filled(&app, 24, 24), ["No"], "{screen}");
}

/// Positions a log got wrong mark nothing and stop nothing.
#[test]
fn a_position_outside_the_line_is_harmless() {
    for (start, end) in [(90, 95), (3, 2), (1, 400)] {
        let mut app = standing(Asking::about(
            "é push",
            vec![command("é push", "é", manual()).at(start, end)],
        ));
        assert!(drawn(&mut app, 80, 24).contains("é push"));
    }
}

/// Every row keeps both edges at any size, and at each size with room for the box
/// at all an answer that runs the line can still be reached.
#[test]
fn the_box_holds_its_frame_and_its_answers_on_narrow_and_short_terminals() {
    for width in [14u16, 20, 40, 60] {
        for height in [9u16, 10, 12, 16, 24] {
            let mut app = app();
            app.apply(three_parts().event());
            for _ in 0..60 {
                let screen = drawn(&mut app, width, height);
                for row in boxed(&screen).lines() {
                    assert_eq!(
                        crate::list::cells(row),
                        width as usize - 2,
                        "{width}x{height}: {row:?}\n{screen}"
                    );
                }
                assert_eq!(filled(&app, width, height), ["No"], "{screen}");
                if whole(&app) {
                    break;
                }
                press(&mut app, KeyCode::PageDown);
            }
            settle(&mut app);
            press(&mut app, KeyCode::Down);
            let screen = drawn(&mut app, width, height);
            assert_eq!(filled(&app, width, height), ["Once"], "{screen}");
            assert_eq!(
                press(&mut app, KeyCode::Enter),
                Action::ResolvePermission(PermissionId::from("perm_1"), PermissionAnswer::Once),
                "{width}x{height}"
            );
        }
    }
}

/// The glob being typed stays on a short screen, with the caret where the typing
/// goes, and so does the reason.
#[test]
fn the_field_being_typed_is_always_on_screen() {
    for (width, height) in [(80u16, 24u16), (40, 12), (40, 10)] {
        let mut app = app();
        app.apply(three_parts().event());
        drawn(&mut app, width, height);
        while !whole(&app) {
            press(&mut app, KeyCode::PageDown);
            drawn(&mut app, width, height);
        }
        settle(&mut app);
        choose(&mut app, 3);
        drawn(&mut app, width, height);
        press(&mut app, KeyCode::Down);
        type_in(&mut app, " Z");
        let screen = drawn(&mut app, width, height);
        assert!(
            screen.contains("│ git push Z"),
            "{width}x{height}: {screen}"
        );
        let (cells, caret) = buffer(&app, width, height);
        assert_eq!(
            cells[(caret.x - 1, caret.y)].symbol(),
            "Z",
            "{width}x{height}: {screen}"
        );
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Tab);
        type_in(&mut app, "no Q");
        let screen = drawn(&mut app, width, height);
        let (cells, caret) = buffer(&app, width, height);
        assert_eq!(
            cells[(caret.x - 1, caret.y)].symbol(),
            "Q",
            "{width}x{height}: {screen}"
        );
    }
}

/// A long list of parts scrolls like the line does, and has to be read as well.
#[test]
fn many_parts_are_read_to_the_end_too() {
    let items: Vec<_> = (0..40)
        .map(|n| command(&format!("tool{n} run"), "tool", manual()))
        .collect();
    let mut app = app();
    app.apply(Asking::about("make all", items).event());
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("Lines 1-"), "{screen}");
    assert!(screen.contains("PageUp/PageDown to scroll"), "{screen}");
    assert!(!screen.contains("Once"), "{screen}");
    for _ in 0..10 {
        press(&mut app, KeyCode::PageDown);
        drawn(&mut app, 80, 24);
    }
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("tool39 run"), "{screen}");
    assert!(screen.contains("Once"), "{screen}");
    press(&mut app, KeyCode::PageUp);
    let screen = drawn(&mut app, 80, 24);
    assert!(!screen.contains("tool39 run"), "{screen}");
    assert!(screen.contains("Once"), "read once is read: {screen}");
}

/// The reply that asked for a call, as a provider that streamed no fragment of it
/// leaves it.
fn reply() -> CommittedPayload {
    replying(r#"{"command":"git push origin main","description":"Publish the branch"}"#)
}

fn replying(arguments: &str) -> CommittedPayload {
    CommittedPayload::ModelResponse {
        req_id: "req_1".into(),
        msg_id: "msg_1".into(),
        blocks: vec![AssistantBlock::ToolCall(ToolCall::new(
            "call_1".into(),
            "bash".to_owned(),
            arguments.to_owned(),
        ))],
        finish_reason: FinishReason::new("tool_calls"),
        usage: Usage::default(),
        latency_ms: 0,
        thought_ms: None,
        reply_blob: None,
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }
}

/// A call waiting for permission has started nothing, and its row is there all the
/// same, however the provider sent the call.
#[test]
fn a_waiting_call_is_in_the_transcript_before_it_starts() {
    let mut app = app();
    app.apply(event(reply()));
    app.apply(Asking::push().event());
    let screen = drawn(&mut app, 80, 24);
    let transcript = &screen[..screen.find('╭').expect("the box")];
    assert!(transcript.contains("Publish the branch"), "{screen}");
    assert!(transcript.contains("git push origin main"), "{screen}");
    assert!(
        !boxed(&screen).contains("Publish the branch"),
        "the model's own words are not in the box: {screen}"
    );
}

/// The same line does something else in another project, so a call that names a
/// folder has it on a row of its own, which nothing in the line can imitate.
#[test]
fn a_call_that_names_a_folder_shows_it() {
    let shown = |arguments: &str, asking: Asking| {
        let mut app = app();
        app.apply(event(replying(arguments)));
        app.apply(asking.event());
        boxed(&drawn(&mut app, 80, 24))
    };
    let elsewhere = r#"{"command":"git push origin main","dir":"../other\u001b[2K"}"#;
    let screen = shown(elsewhere, Asking::push());
    assert!(screen.contains(r"│ Folder:  ../other\u{1b}[2K"), "{screen}");

    for own in [
        r#"{"command":"git push origin main"}"#,
        r#"{"command":"git push origin main","dir":"."}"#,
    ] {
        let screen = shown(own, Asking::push());
        assert!(!screen.contains("Folder:"), "{screen}");
    }

    let line = "git push\nFolder:  /safe";
    let screen = shown(
        elsewhere,
        Asking::about(line, vec![command("git push", "git push", manual())]),
    );
    assert_eq!(screen.matches("│ Folder:").count(), 1, "{screen}");
}

#[test]
fn an_agents_question_says_who_asks_and_where_it_runs() {
    let mut app = standing_agent(Asking::by_agent("perm_1", "2.1", "make a"));
    insta::assert_snapshot!(boxed(&drawn(&mut app, 80, 24)));
}

/// A model names its agents, so a name can no more act on the terminal than a line can.
#[test]
fn a_hostile_agent_is_spelled_out() {
    let mut asking = Asking::by_agent("perm_1", "1", "make a");
    asking.agent = Some(
        servo_agent_plugin_sdk::AskingAgent::new("1", "a\u{1b}[2J\nCommand: ls")
            .in_dir("/w/\u{202e}x"),
    );
    let mut app = standing_agent(asking);
    let screen = drawn(&mut app, 80, 24);
    assert!(
        screen.contains("Agent:   1 a\\u{1b}[2J\\nCommand: ls"),
        "{screen}"
    );
    assert!(screen.contains("/w/\\u{202e}x"), "{screen}");
}

fn standing_agent(asking: Asking) -> crate::app::App {
    let mut app = crate::app::permission::tests::app();
    app.apply(asking.event());
    drawn(&mut app, 80, 24);
    settle(&mut app);
    app
}

/// An earlier command there can have changed what this one does, so the box says
/// where it runs and names what they changed.
#[test]
fn a_question_about_a_named_shell_says_what_its_commands_changed() {
    let asking = |changed: &[&str]| Asking {
        shell: Some(servo_agent_plugin_sdk::AskingShell::new(
            "py",
            "/work/api",
            changed.iter().map(|name| (*name).to_owned()).collect(),
        )),
        ..Asking::push()
    };
    let mut app = standing(asking(&["GIT_EXTERNAL_DIFF", "PATH"]));
    insta::assert_snapshot!(boxed(&drawn(&mut app, 80, 24)));

    let screen = drawn(&mut standing(asking(&[])), 80, 24);
    assert!(screen.contains("Shell:   py"), "{screen}");
    assert!(!screen.contains("Earlier commands"), "{screen}");
}

/// The question whether the model may start a workflow with every part.
fn starting() -> PermissionItem {
    let diagram = "flowchart LR\n  b0[\"Find<br/>agent\"]\n  subgraph g0[\"Improve: up to 3 \
                   times\"]\n    b1[\"Fix<br/>agent\"]\n    b2{{\"Test<br/>cargo test\"}}\n  \
                   end\n  b3{\"Sure<br/>asks you\"}\n  b1 --> b2\n  b2 --> b1\n  b0 --> g0\n  \
                   g0 --> b3";
    let start = WorkflowStart::new("fix-bug", "Find the cause of a bug and fix it")
        .with_warning(Some("This workflow is new in this project.".to_owned()))
        .with_inputs(vec![
            WorkflowGiven::new("issue", "The cart total is off by one cent", false),
            WorkflowGiven::new("file", "@src/cart.rs", true),
        ])
        .with_steps(vec!["Find".to_owned(), "Improve: up to 3 times".to_owned()])
        .with_diagram(diagram.to_owned())
        .with_limits("Stops at $5.00 or after 1h".to_owned())
        .with_updates(Some("Servo looks in after every 2 steps".to_owned()));
    let cause =
        PermissionCause::start_workflow(start.question(), start.lines(), Some(Box::new(start)));
    let line = "workflow start fix-bug";
    command(line, line, cause)
}

/// A workflow the model starts is asked about as what it is, and not as the command that
/// starts it.
#[test]
fn a_start_shows_what_would_begin() {
    let asking = || Asking::about("workflow start fix-bug", vec![starting()]);
    let mut app = standing(asking());
    insta::assert_snapshot!(boxed(&drawn(&mut app, 100, 50)));
    assert_eq!(filled(&app, 100, 50), ["Start"]);
    let (buffer, _) = buffer(&app, 100, 50);
    let tone = |text: &str, role: Role| {
        let rows = buffer.content().chunks(100);
        let mut cells = rows.flat_map(|row| row.windows(text.len()));
        let shown = cells.find(|cells| {
            cells
                .iter()
                .map(|cell| cell.symbol())
                .eq(text.split("").filter(|it| !it.is_empty()))
        });
        let shown = shown.unwrap_or_else(|| panic!("{text} is shown"));
        assert_eq!(Some(shown[0].fg), app.palette.style(role).fg, "{text}");
    };
    tone("Fix Bug", Role::Workflow);
    tone("Description", Role::Dim);
    tone("This workflow is new", Role::Warn);
    tone("issue", Role::Workflow);
    tone("@src/cart.rs", Role::Steer);
    tone("Find  ", Role::Steer);
    tone("Test", Role::Accent);
    tone("Sure", Role::Warn);
    let narrow = boxed(&drawn(&mut app, 40, 60));
    assert!(narrow.contains("Improve: up to 3 times"), "{narrow}");
    insta::assert_snapshot!("a_start_in_a_narrow_box", narrow);

    // The answers are there before all of it was on screen.
    let mut app = standing(asking());
    let low = drawn(&mut app, 100, 18);
    assert!(!whole(&app) && low.contains("Lines 1-"), "{low}");
    assert!(low.contains("Start, and always allow Servo to run this workflow"));
    assert!(matches!(
        press(&mut app, KeyCode::Enter),
        Action::ResolvePermission(_, PermissionAnswer::Once)
    ));
}

#[test]
fn a_start_is_always_allowed_by_its_name_or_cancelled() {
    let asking = || Asking::about("workflow start fix-bug", vec![starting()]);
    let mut app = standing(asking());
    drawn(&mut app, 100, 50);
    press(&mut app, KeyCode::Down);
    let Action::ResolvePermission(_, PermissionAnswer::Always(patterns)) =
        press(&mut app, KeyCode::Enter)
    else {
        panic!("it is kept at once");
    };
    let patterns: Vec<_> = patterns.iter().map(|each| each.pattern.as_str()).collect();
    assert_eq!(patterns, ["workflow start fix-bug"]);

    let mut app = standing(asking());
    drawn(&mut app, 100, 50);
    press(&mut app, KeyCode::Up);
    assert_eq!(filled(&app, 100, 50), ["Cancel"]);
    press(&mut app, KeyCode::Tab);
    let screen = drawn(&mut app, 100, 50);
    assert!(screen.contains("Cancel with this"), "{screen}");
    press(&mut app, KeyCode::Tab);
    assert_eq!(filled(&app, 100, 50), ["Cancel"]);
    assert!(matches!(
        press(&mut app, KeyCode::Enter),
        Action::ResolvePermission(_, PermissionAnswer::Deny { .. })
    ));
}

/// What else a plugin asks about before it does it keeps the answers of a line.
#[test]
fn other_work_is_asked_about_in_lines() {
    let about = ["Limits: $5.00", "Before: $2.00"]
        .map(str::to_owned)
        .to_vec();
    let cause = PermissionCause::start("Raise the limits of the workflow fix?", about);
    let line = "workflow change";
    let mut app = standing(Asking::about(line, vec![command(line, line, cause)]));
    let screen = boxed(&drawn(&mut app, 80, 30));
    assert!(screen.contains("Raise the limits of the workflow fix?"));
    assert!(screen.contains("Before: $2.00") && screen.contains("No "));
    let narrow = drawn(&mut app, 24, 30);
    assert!(narrow.contains("Raise the limit"), "{narrow}");
}

/// One answer runs all of a line, so what else is on it can't stay out of the box.
#[test]
fn a_line_with_more_on_it_is_shown_in_place_of_what_would_start() {
    let cause = PermissionCause::start("Ask another session?", vec!["Why Redis?".to_owned()]);
    let line = "session ask 01K3TA why; rm notes.md";
    let items = vec![
        command(line, "session ask 01K3TA why", cause),
        command(
            line,
            "rm notes.md",
            PermissionCause::mode(servo_agent_plugin_sdk::PermissionMode::Manual, None),
        ),
    ];
    let mut app = standing(Asking::about(line, items));
    let screen = boxed(&drawn(&mut app, 80, 30));
    assert!(screen.contains("Run this command?"), "{screen}");
    assert!(screen.contains("rm notes.md"), "{screen}");
}
