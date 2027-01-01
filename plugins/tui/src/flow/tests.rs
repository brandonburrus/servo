use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::palette::Theme;
use servo_agent_plugin_sdk::{BrowserCell, DiagramEnd, DiagramGroup, DiagramLink};

use super::*;

fn palette() -> Palette {
    Palette::new(Theme::dark(), true, false)
}

fn state(mark: &str, says: &str) -> Vec<BrowserCell> {
    vec![
        BrowserCell::new(mark, Role::User),
        BrowserCell::new(says, Role::Dim),
    ]
}

/// Three steps, of which the middle one has two for each of `files`.
fn convert(files: &[&str]) -> Diagram {
    let open = PageAction::new("open", Some(PageKey::Enter), "Open");
    let mut boxes = vec![DiagramBox::new("find", "Find").with_state(state("✓", "24s"))];
    let mut links = Vec::new();
    for file in files {
        for step in ["Rewrite", "Test"] {
            let each = DiagramBox::new(format!("{step} {file}"), format!("{step}: {file}"));
            let each = each
                .with_state(state("◆", "9s"))
                .with_inside(Some(0))
                .with_about(BrowserCell::new(format!("Works on {file}"), Role::Dim))
                .with_actions(vec![open.clone()]);
            boxes.push(each);
        }
        let last = boxes.len() - 1;
        links.push(DiagramLink::new(
            DiagramEnd::Box(last - 1),
            DiagramEnd::Box(last),
        ));
    }
    boxes.push(DiagramBox::new("merge", "Merge").with_state(state("○", "waiting")));
    let last = boxes.len() - 1;
    links.push(DiagramLink::new(DiagramEnd::Box(0), DiagramEnd::Group(0)));
    links.push(DiagramLink::new(
        DiagramEnd::Group(0),
        DiagramEnd::Box(last),
    ));
    let groups = vec![DiagramGroup::new("Convert: 1 of 2", None)];
    let stop = PageAction::new("stop", Some(PageKey::Letter('x')), "Stop");
    Diagram::new(boxes, groups, links).with_actions(vec![stop])
}

fn screen(flow: &Flow, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let palette = palette();
    terminal
        .draw(|frame| draw(frame, frame.area(), flow, &palette))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let rows = (0..height).map(|y| {
        let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
        row.trim_end().to_owned()
    });
    rows.collect::<Vec<_>>().join("\n")
}

fn press(flow: &mut Flow, code: KeyCode) -> Control {
    let control = flow.key(Keymap::standard(), &KeyEvent::from(code));
    screen(flow, 60, 16);
    control
}

fn on(flow: &Flow) -> &str {
    &flow.on().unwrap().id
}

#[test]
fn boxes_are_drawn_from_left_to_right() {
    let flow = Flow::new("Convert Files".to_owned(), convert(&["a.js", "b.js"]));
    insta::assert_snapshot!(screen(&flow, 130, 24));
}

#[test]
fn the_view_follows_from_box_to_box() {
    let mut flow = Flow::new("Convert Files".to_owned(), convert(&["a.js", "b.js"]));
    let first = screen(&flow, 60, 16);
    assert!(
        first.contains("Find") && !first.contains("Merge"),
        "{first}"
    );
    press(&mut flow, KeyCode::Right);
    assert!(on(&flow).starts_with("Rewrite"), "{}", on(&flow));
    press(&mut flow, KeyCode::Right);
    assert!(on(&flow).starts_with("Test"), "{}", on(&flow));
    let was = on(&flow).to_owned();
    let (there, back) = match was.ends_with("a.js") {
        true => (KeyCode::Down, KeyCode::Up),
        false => (KeyCode::Up, KeyCode::Down),
    };
    press(&mut flow, there);
    assert_ne!(on(&flow), was);
    assert!(on(&flow).starts_with("Test"), "{}", on(&flow));
    press(&mut flow, back);
    assert_eq!(on(&flow), was);
    press(&mut flow, KeyCode::Right);
    assert_eq!(on(&flow), "merge");
    let last = screen(&flow, 60, 16);
    assert!(last.contains("Merge") && !last.contains("Find"), "{last}");
    // There is nothing after it.
    press(&mut flow, KeyCode::Right);
    assert_eq!(on(&flow), "merge");
}

#[test]
fn a_box_does_what_it_can_and_the_page_what_it_can() {
    let mut flow = Flow::new("Convert Files".to_owned(), convert(&["a.js"]));
    screen(&flow, 130, 24);
    assert!(matches!(press(&mut flow, KeyCode::Enter), Control::Stay));
    press(&mut flow, KeyCode::Right);
    let Control::Act(act) = press(&mut flow, KeyCode::Enter) else {
        panic!("it opens");
    };
    assert_eq!(
        (act.action.as_str(), act.row()),
        ("open", Some("Rewrite a.js"))
    );
    let Control::Act(act) = press(&mut flow, KeyCode::Char('x')) else {
        panic!("it stops");
    };
    assert_eq!(act.action, "stop");
    let Control::Copy(text) = press(&mut flow, KeyCode::Char('c')) else {
        panic!("it copies");
    };
    assert!(text.starts_with("flowchart LR\n"), "{text}");
    assert!(text.contains("b1[\"Rewrite: a.js<br/>◆ 9s\"]"), "{text}");
    assert!(matches!(press(&mut flow, KeyCode::Esc), Control::Close));
}

#[test]
fn a_click_goes_to_a_box_and_then_opens_it() {
    let mut flow = Flow::new("Convert Files".to_owned(), convert(&["a.js"]));
    let shown = screen(&flow, 130, 24);
    let (y, row) = shown
        .lines()
        .enumerate()
        .find(|(_, row)| row.contains("Test: a.js"))
        .expect("it is on");
    let x = row.split("Test: a.js").next().unwrap().chars().count();
    let (x, y) = (u16::try_from(x).unwrap(), u16::try_from(y).unwrap());
    assert!(matches!(flow.click(x, y), Control::Stay));
    assert_eq!(on(&flow), "Test a.js");
    assert!(matches!(flow.click(x, y), Control::Act(_)));
    assert!(matches!(flow.click(0, 0), Control::Stay));
}

#[test]
fn a_new_state_moves_nothing_and_the_person_stays() {
    let mut flow = Flow::new("Convert Files".to_owned(), convert(&["a.js"]));
    screen(&flow, 60, 16);
    press(&mut flow, KeyCode::Right);
    let scroll = flow.scroll.get();
    let mut next = convert(&["a.js"]);
    next.boxes[1].state = state("✓", "1m 12s");
    flow.show("Convert Files".to_owned(), next);
    let shown = screen(&flow, 60, 16);
    assert!(shown.contains("✓ 1m 12s"), "{shown}");
    assert_eq!((on(&flow), flow.scroll.get()), ("Rewrite a.js", scroll));

    // Other boxes are another layout, and the box that the person is on is found in it.
    flow.show("Convert Files".to_owned(), convert(&["0.js", "a.js"]));
    screen(&flow, 60, 16);
    assert_eq!(on(&flow), "Rewrite a.js");
    flow.show("Convert Files".to_owned(), convert(&["0.js"]).with_start(2));
    assert_eq!(on(&flow), "Test 0.js");
}

#[test]
fn one_that_is_too_large_is_shown_as_its_text() {
    let files: Vec<String> = (0..200).map(|at| format!("{at}.js")).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let mut flow = Flow::new("Convert Files".to_owned(), convert(&files));
    let shown = screen(&flow, 80, 20);
    assert!(shown.contains("flowchart LR"), "{shown}");
    assert!(shown.contains("too large to draw here"), "{shown}");
    press(&mut flow, KeyCode::Down);
    press(&mut flow, KeyCode::PageDown);
    assert!(!screen(&flow, 80, 20).contains("flowchart LR"));
}

#[test]
fn wide_letters_are_cut_whole() {
    let mut row = Vec::new();
    put("a日b", Role::Prose, &mut row);
    assert_eq!(row.len(), 4);
    let says = |first, width| {
        let spans = window(&row, first, width, &palette());
        spans
            .iter()
            .map(|span| span.content.to_string())
            .collect::<String>()
    };
    assert_eq!(says(0, 2), "a ");
    assert_eq!(says(0, 3), "a日");
    assert_eq!(says(2, 2), " b");
}

#[test]
fn one_that_is_smaller_than_the_page_stands_in_its_middle() {
    let mut flow = Flow::new("Convert Files".to_owned(), convert(&["a.js"]));
    let shown = screen(&flow, 160, 40);
    let inside: Vec<Vec<char>> = shown
        .lines()
        .skip(1)
        .take(40 - 2 - ABOUT - 1)
        .map(|row| row.chars().skip(2).take(156).collect())
        .collect();
    let is_drawn = |row: &&Vec<char>| row.iter().any(|cell| *cell != ' ');
    let above = inside.iter().take_while(|row| !is_drawn(row)).count();
    let below = inside.iter().rev().take_while(|row| !is_drawn(row)).count();
    assert!(above > 2 && above.abs_diff(below) <= 1, "{shown}");
    let blank = |row: &Vec<char>| row.iter().take_while(|cell| **cell == ' ').count();
    let left = inside.iter().map(blank).min().unwrap();
    let ends = inside
        .iter()
        .map(|row| row.iter().rev().take_while(|cell| **cell == ' ').count());
    let right = ends.min().unwrap();
    assert!(
        left > 2 && left.abs_diff(right) <= 1,
        "{left} {right}\n{shown}"
    );

    // The free room around it is no box.
    assert!(matches!(flow.click(3, 2), Control::Stay));
    assert_eq!(on(&flow), "find");
}
