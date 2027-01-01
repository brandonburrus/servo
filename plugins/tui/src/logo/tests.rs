use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::palette::Theme;
use servo_agent_plugin_sdk::{Logo, Presentation};

use super::*;
use crate::app::App;
use crate::history::History;

const UPRIGHT: Pose = Pose {
    sway: 0.0,
    turn: 0.0,
};

fn exact() -> Palette {
    Palette::new(Theme::dark(), true, false)
}

/// The mean column of the cells that show `face`, from the middle of the mark.
fn lean_of(face: Face, pose: Pose) -> f32 {
    let rows = 16;
    let shown: Vec<f32> = cells(rows, pose)
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.is_some_and(|(_, shown)| shown == face))
        .map(|(at, _)| (at % usize::from(rows * 2)) as f32 - f32::from(rows))
        .collect();
    assert!(!shown.is_empty(), "no cell shows {face:?}");
    shown.iter().sum::<f32>() / shown.len() as f32
}

fn drawn(width: u16, height: u16, palette: &Palette) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a terminal");
    terminal
        .draw(|frame| draw(frame, frame.area(), 0, palette))
        .expect("a frame");
    terminal
}

fn braille(terminal: &Terminal<TestBackend>) -> Vec<(u16, u16)> {
    let buffer = terminal.backend().buffer();
    let area = buffer.area;
    (area.y..area.bottom())
        .flat_map(|y| (area.x..area.right()).map(move |x| (x, y)))
        .filter(|at| {
            buffer[*at]
                .symbol()
                .chars()
                .all(|c| ('\u{2801}'..='\u{28ff}').contains(&c))
        })
        .collect()
}

#[test]
fn the_lines_of_the_mark_are_on_it_and_what_is_between_them_is_not() {
    for (u, v) in [
        (233.0, 0.0),
        (0.0, -233.0),
        (63.0, 0.0),
        (309.0, 0.0),
        (-93.0, 161.0),
    ] {
        assert!(on_mark(u, v), "({u}, {v}) is on a line");
    }
    // The hub is hollow, and there is nothing between a spoke and the rim's teeth.
    for (u, v) in [(0.0, 0.0), (150.0, -80.0), (-150.0, 0.0)] {
        assert!(!on_mark(u, v), "({u}, {v}) is between the lines");
    }
}

#[test]
fn a_line_ends_round_and_nothing_is_past_the_reach() {
    assert!(on_mark(330.0, 0.0), "the round end of the long spoke");
    assert!(!on_mark(332.0, 0.0));
    assert!(!on_mark(309.0, 23.0));
    assert!(!on_mark(REACH + 1.0, 0.0));
    assert!(!on_mark(f32::NAN, 0.0));
}

#[test]
fn a_sway_shows_the_depth_on_the_side_it_turns_away_from() {
    let left = Pose {
        sway: -SWAY,
        ..UPRIGHT
    };
    let right = Pose {
        sway: SWAY,
        ..UPRIGHT
    };
    let (to_left, to_right) = (lean_of(Face::Side, left), lean_of(Face::Side, right));
    assert!(
        to_left * to_right < 0.0,
        "{to_left} and {to_right} are on one side"
    );
    // The face stays in the middle either way.
    assert!(lean_of(Face::Front, left).abs() < 2.0);
}

#[test]
fn the_mark_turns_in_its_own_plane() {
    let quarter = Pose {
        turn: TAU / 4.0,
        ..UPRIGHT
    };
    assert_ne!(cells(16, UPRIGHT), cells(16, quarter));
    // The long spoke points right, then down.
    let (right, down) = (UPRIGHT.meets(280.0, 0.0), quarter.meets(0.0, 280.0));
    assert_eq!((right, down), (Some(Face::Front), Some(Face::Front)));
    assert_eq!(quarter.meets(280.0, 0.0), None);
}

#[test]
fn a_pose_holds_for_a_few_ticks_and_comes_back() {
    let start = Pose::at(0);
    assert!((start.sway + SWAY).abs() < 1e-6 && start.turn == 0.0);
    let held = Pose::at(EVERY - 1);
    assert_eq!((held.sway, held.turn), (start.sway, start.turn));
    assert_ne!(Pose::at(EVERY).turn, start.turn);
    // Half a sway later it leans as far the other way.
    let half = Pose::at(SWAY_MS / 2 / TICK_MS);
    assert!((half.sway - SWAY).abs() < 0.01, "{}", half.sway);
    // The count wraps without a panic.
    let _ = Pose::at(u64::MAX);
}

#[test]
fn the_mark_is_in_the_middle_and_leaves_the_rows_under_it() {
    let area = Rect::new(2, 1, 100, 40);
    let at = place(area).expect("there is room");
    assert_eq!((at.width, at.height), (TALLEST * 2, TALLEST));
    assert_eq!(at.x - area.x, area.right() - at.right());
    assert!(at.bottom() <= area.bottom() - BELOW);
    // A shorter one is smaller, and still twice as wide in cells as it is tall.
    let small = place(Rect::new(0, 0, 80, 17)).expect("there is room");
    assert_eq!((small.width, small.height), (30, 15));
}

#[test]
fn there_is_no_mark_where_it_would_be_a_smear() {
    assert_eq!(place(Rect::new(0, 0, 80, SHORTEST + BELOW - 1)), None);
    assert_eq!(
        place(Rect::new(0, 0, SHORTEST * 2 - 1, SHORTEST + BELOW)),
        None
    );
    assert_eq!(place(Rect::new(0, 0, 80, 0)), None);
    assert!(place(Rect::new(0, 0, SHORTEST * 2, SHORTEST + BELOW)).is_some());
}

#[test]
fn the_face_is_fainter_than_faint_and_the_side_fainter_still() {
    let (front, side) = tones(&exact()).expect("there are tones");
    assert_eq!(front.fg, Some(Color::Rgb(60, 59, 63)));
    assert_eq!(side.fg, Some(Color::Rgb(41, 40, 45)));
    // On paper they are mixed into the paper instead.
    let (front, _) = tones(&Palette::new(
        Theme::builtin("light").expect("a theme"),
        true,
        false,
    ))
    .expect("there are tones");
    let Some(Color::Rgb(r, ..)) = front.fg else {
        panic!("an exact tone");
    };
    assert!(r > 0x75, "{r} is lighter than the faint ink");
}

#[test]
fn sixteen_colours_have_one_tone_and_no_colour_has_no_mark() {
    let slots = Palette::new(Theme::dark(), false, false);
    let (front, side) = tones(&slots).expect("there are tones");
    assert_eq!(front, side);
    assert_eq!(front, slots.style(Role::Faint));
    assert!(!shows(&Palette::none()));
    assert!(braille(&drawn(80, 30, &Palette::none())).is_empty());
}

#[test]
fn it_is_drawn_in_its_place_and_nowhere_else() {
    let terminal = drawn(80, 30, &exact());
    let at = place(Rect::new(0, 0, 80, 30)).expect("there is room");
    let dots = braille(&terminal);
    assert!(dots.len() > 100, "{} cells", dots.len());
    assert!(dots.iter().all(|&(x, y)| at.contains((x, y).into())));
    let buffer = terminal.backend().buffer();
    let (front, side) = tones(&exact()).expect("there are tones");
    let tone = |style: Style| {
        dots.iter()
            .any(|&at| buffer[at].fg == style.fg.expect("a tone"))
    };
    assert!(tone(front) && tone(side));
    assert!(braille(&drawn(80, 10, &exact())).is_empty());
}

#[test]
fn only_an_empty_conversation_on_a_terminal_has_it() {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.set_palette(exact());
    assert!(!app.shows_logo(), "nothing turned it on");
    app.logo = true;
    assert!(app.shows_logo());
    // It moves, so the surface draws again though nothing else changed.
    let draws = (0..EVERY * 2).filter(|_| app.spin()).count();
    assert_eq!(draws, 2);
    app.set_palette(Palette::none());
    assert!(!app.shows_logo());
    assert_eq!((0..EVERY * 2).filter(|_| app.spin()).count(), 0);
}

#[test]
fn the_setting_holds_the_mark_still_or_leaves_it_out() {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.set_palette(exact());
    app.logo = true;
    for (logo, shown, draws) in [
        (Logo::Still, true, 0),
        (Logo::Off, false, 0),
        (Logo::Moving, true, 2),
    ] {
        app.present(&Presentation::default().with_logo(logo));
        assert_eq!(app.shows_logo(), shown, "{logo:?}");
        assert_eq!(
            (0..EVERY * 2).filter(|_| app.spin()).count(),
            draws,
            "{logo:?}"
        );
    }
}
