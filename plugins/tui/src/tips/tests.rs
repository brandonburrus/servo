use jiff::civil::date;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::history::History;
use crate::menu::Candidate;

/// A surface that offers every command the tips name, with `known` remembered at a file.
fn surface(known: Tips) -> App {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    let commands = TIPS.iter().flat_map(|tip| parts(tip.says));
    app.candidates = commands
        .filter_map(|part| match part {
            Part::Typed(typed) => typed.strip_prefix('/')?.split(' ').next(),
            _ => None,
        })
        .chain(["voice"])
        .map(|name| Candidate {
            name: name.to_owned(),
            ..Candidate::default()
        })
        .collect();
    app.tips = known;
    app
}

/// The tip of the next conversation of the person whose tips are in `file`.
fn next(file: &std::path::Path) -> &'static str {
    let mut app = surface(Tips::at(Some(file.to_owned())));
    app.choose_tip();
    app.tip().expect("there is always one")
}

#[test]
fn the_opener_goes_by_the_time_of_day_and_the_weekend() {
    let all = |list: &[&'static str], at: DateTime| {
        for pick in 0..12 {
            let said = opener(at, pick);
            assert!(list.contains(&said) || ANY_TIME.contains(&said), "{said}");
        }
        assert_eq!(opener(at, 0), list[0]);
    };
    // A Thursday.
    let day = date(2026, 12, 24);
    all(NIGHT, day.at(4, 59, 0, 0));
    all(MORNING, day.at(5, 0, 0, 0));
    all(AFTERNOON, day.at(12, 0, 0, 0));
    all(EVENING, day.at(17, 0, 0, 0));
    all(NIGHT, day.at(22, 0, 0, 0));
    let saturday = date(2026, 12, 26);
    all(WEEKEND, saturday.at(12, 0, 0, 0));
    all(NIGHT, saturday.at(23, 0, 0, 0));
}

#[test]
fn every_name_in_a_tip_is_a_key_or_is_typed() {
    let mut ids = HashSet::new();
    for tip in TIPS {
        assert!(ids.insert(tip.id), "{} twice", tip.id);
        for part in parts(tip.says) {
            if let Part::Typed(typed) = part {
                let known = ["/", "@", "#", "!", "servo ", "git "];
                assert!(known.iter().any(|sign| typed.starts_with(sign)), "{typed}");
            }
        }
    }
}

#[test]
fn each_conversation_shows_the_next_tip_and_then_any() {
    let home = tempfile::tempdir().expect("a home");
    let file = home.path().join("tips");
    let shown: Vec<_> = TIPS.iter().map(|_| next(&file)).collect();
    assert_eq!(shown, TIPS.iter().map(|tip| tip.says).collect::<Vec<_>>());
    assert!(shown.contains(&next(&file)));
}

#[test]
fn a_tip_about_what_was_used_is_passed_over() {
    let home = tempfile::tempdir().expect("a home");
    let file = home.path().join("tips");
    let mut app = surface(Tips::at(Some(file.clone())));
    app.history.push("/help").expect("it is kept");
    app.history.push("look at @src/lib.rs").expect("it is kept");
    app.history.push("fix #12").expect("it is kept");
    app.tips.pressed(KeyAction::Browse);
    let new: Vec<_> = TIPS
        .iter()
        .filter(|tip| !parts(tip.says).iter().any(|part| used(*part, &app)))
        .map(|tip| tip.id)
        .collect();
    for known in ["commands", "help", "files", "example", "open", "number"] {
        assert!(!new.contains(&known), "{known}");
    }
    assert!(new.contains(&"diff"));
    assert!(new.contains(&"mention"), "a file is no agent");
    // The key is remembered for the sessions after this one.
    assert!(Tips::at(Some(file)).known.contains("transcript.browse"));
}

#[test]
fn a_tip_about_what_is_not_there_is_not_shown() {
    let mut app = surface(Tips::default());
    app.candidates.retain(|command| command.name != "voice");
    let dictate = Part::Key(KeyAction::Dictate);
    assert!(!works(dictate, &app));
    assert!(works(Part::Typed("/worktree new"), &app));
    app.candidates.retain(|command| command.name != "worktree");
    assert!(!works(Part::Typed("/worktree new"), &app));
    assert!(works(Part::Typed(AN_AGENT), &app));
    app.candidates.retain(|command| command.name != "agents");
    assert!(!works(Part::Typed(AN_AGENT), &app));
    assert!(works(Part::Typed("#"), &app));
    let nowhere = servo_agent_plugin_sdk::Completions::default().with_absent(true);
    app.numbers.offer("", nowhere);
    assert!(!works(Part::Typed("#"), &app));
}

/// The colors that the field and `/help` give each of them.
#[test]
fn what_a_tip_names_has_the_color_it_has_elsewhere() {
    let palette = Palette::default();
    for typed in TIPS.iter().flat_map(|tip| parts(tip.says)) {
        let Part::Typed(typed) = typed else {
            continue;
        };
        let role = match typed {
            "@" | "@src/cart.rs" => Role::Steer,
            "@name" => Role::Agent,
            "#" => Role::GithubOpen,
            "!" => Role::Shell,
            _ => Role::Accent,
        };
        // Alone on the row, after the mark and the label.
        let says: &'static str = Box::leak(format!("{{{typed}}}").into_boxed_str());
        let mut screen = Terminal::new(TestBackend::new(80, 1)).expect("a screen");
        let drawn = screen
            .draw(|frame| draw(frame, frame.area(), says, &palette, &Keymap::default()))
            .expect("it is drawn");
        let first = &drawn.buffer[(9, 0)];
        assert!(typed.starts_with(first.symbol()), "{typed}");
        assert_eq!(Some(first.fg), palette.style(role).fg, "{typed}");
    }
}

/// The first one of all is up while the project loads, before any command is known.
#[test]
fn a_tip_is_there_before_the_commands_are() {
    let mut app = surface(Tips::default());
    let offered = std::mem::take(&mut app.candidates);
    app.choose_early_tip();
    let first = app.tip().expect("a tip");
    assert_eq!(first, "{/help} explains everything by topic");
    app.choose_tip();
    assert_eq!(app.tip(), Some(first));
    app.candidates = offered;
    app.choose_tip();
    assert_eq!(app.tip(), Some(first), "it stays once they are");
    app.candidates.retain(|command| command.name != "help");
    app.choose_tip();
    let other = app.tip().expect("a tip");
    assert_ne!(other, first, "it names what is not there");
}

#[test]
fn tips_can_be_turned_off_and_leave_with_the_first_message() {
    let mut app = surface(Tips::default());
    app.look.tips = false;
    app.choose_tip();
    assert_eq!(app.tip(), None);
    app.look.tips = true;
    app.choose_tip();
    assert!(app.tip().is_some());
    app.feedback("something".to_owned());
    assert_eq!(app.tip(), None);
}

#[test]
fn what_is_typed_and_pressed_stands_out() {
    let mut terminal = Terminal::new(TestBackend::new(70, 2)).expect("a terminal");
    let palette = Palette::default();
    let said = "Start a line with {!} to run a command yourself";
    let keymap = Keymap::default();
    let row = |terminal: &Terminal<TestBackend>| -> String {
        let buffer = terminal.backend().buffer();
        (0..70).map(|x| buffer[(x, 1)].symbol()).collect()
    };
    terminal
        .draw(|frame| draw(frame, frame.area(), said, &palette, &keymap))
        .expect("it draws");
    let drawn = row(&terminal);
    assert_eq!(
        drawn.trim_end(),
        "  ⟡ Tip: Start a line with ! to run a command yourself"
    );
    let at = drawn.chars().position(|ch| ch == '!').expect("the sign") as u16;
    let cell = &terminal.backend().buffer()[(at, 1)];
    assert_eq!(cell.fg, palette.style(Role::Shell).fg.expect("a tone"));
}
