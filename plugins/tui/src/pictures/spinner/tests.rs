use ratatui::layout::Rect;

use super::*;

const CELL: Cell = Cell {
    width: 20,
    height: 40,
};
const INK: Color = Color::Rgb(200, 200, 200);
const PAGE: Option<Rgb> = Some((0, 0, 0));

fn row(text: &str, color: Color) -> Buffer {
    let width = text.chars().count() as u16;
    let mut buffer = Buffer::empty(Rect::new(0, 0, width, 1));
    buffer.set_string(0, 0, text, Style::new().fg(color));
    buffer
}

fn symbols(buffer: &Buffer) -> Vec<&str> {
    buffer.content.iter().map(Drawn::symbol).collect()
}

/// The cells of `buffer` that an image took.
fn taken(buffer: &Buffer) -> Vec<usize> {
    let cells = buffer.content.iter().enumerate();
    cells
        .filter(|(_, cell)| cell.symbol().starts_with(PLACE))
        .map(|(at, _)| at)
        .collect()
}

#[test]
fn a_mark_and_the_blanks_beside_it_become_a_frame() {
    let mut store = Store::default();
    let mut buffer = row(&format!(" {MARK} on"), INK);
    let sends = place(&mut store, &mut buffer, Some(CELL), 2, PAGE);
    assert_eq!(sends.matches("a=T,U=1,f=100").count(), FRAMES as usize);
    assert_eq!(sends.matches("c=3,r=1,").count(), FRAMES as usize);
    let cells = [
        "\u{10eeee}\u{305}\u{305}",
        "\u{10eeee}\u{305}\u{30d}",
        "\u{10eeee}\u{305}\u{30e}",
        "o",
        "n",
    ];
    assert_eq!(symbols(&buffer), cells);
    let [_, red, green, blue] = (FIRST + 2).to_be_bytes();
    for cell in &buffer.content[..3] {
        assert_eq!(cell.fg, Color::Rgb(red, green, blue));
    }
}

#[test]
fn a_mark_with_one_blank_takes_two_cells() {
    for (text, cells) in [
        (format!("{MARK} on"), [0, 1]),
        (format!("x{MARK} on"), [1, 2]),
        (format!("on {MARK}"), [2, 3]),
    ] {
        let mut buffer = row(&text, INK);
        let sends = place(&mut Store::default(), &mut buffer, Some(CELL), 0, PAGE);
        assert!(sends.contains("c=2,r=1,"));
        assert_eq!(taken(&buffer), cells, "{text:?}");
    }
}

/// The buffer has a blank behind a wide character, for the cell that it covers.
#[test]
fn an_image_does_not_go_under_a_wide_character() {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
    buffer.set_string(0, 0, "構", Style::new());
    buffer.set_string(2, 0, MARK, Style::new().fg(INK));
    place(&mut Store::default(), &mut buffer, Some(CELL), 0, PAGE);
    assert_eq!(taken(&buffer), [2, 3]);
}

/// The last cell of a row and the first of the next are not beside each other.
#[test]
fn an_image_stays_in_its_row() {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 2));
    buffer.set_string(0, 0, "x", Style::new());
    buffer.set_string(1, 0, MARK, Style::new().fg(INK));
    place(&mut Store::default(), &mut buffer, Some(CELL), 0, PAGE);
    assert_eq!(symbols(&buffer), ["x", "⋯", " ", " "]);
}

#[test]
fn frames_are_sent_once_for_each_colour_and_again_after_a_cleared_screen() {
    let marked = |color| row(&format!(" {MARK} "), color);
    let mut store = Store::default();
    let draw = |store: &mut Store, color| place(store, &mut marked(color), Some(CELL), 0, PAGE);
    draw(&mut store, INK);
    assert_eq!(draw(&mut store, INK), "");
    let sends = draw(&mut store, Color::Rgb(1, 2, 3));
    assert!(sends.contains(&format!("i={},", FIRST + FRAMES)));
    let deletes = store.spins.deletes();
    assert_eq!(deletes.matches("a=d").count(), 2 * FRAMES as usize);
    store.forget();
    assert_eq!(store.spins.deletes(), "");
    assert!(!draw(&mut store, INK).is_empty());
}

#[test]
fn a_mark_with_no_image_is_a_small_one() {
    let between = row(&format!("x{MARK}x"), INK);
    let no_colour = row(&format!(" {MARK} "), Color::Cyan);
    for mut buffer in [between, no_colour] {
        let sends = place(&mut Store::default(), &mut buffer, Some(CELL), 0, PAGE);
        assert_eq!(sends, "");
        assert_eq!(buffer.content[1].symbol(), "⋯");
    }
    let mut unsized_cell = row(&format!(" {MARK} "), INK);
    place(&mut Store::default(), &mut unsized_cell, None, 0, PAGE);
    assert_eq!(symbols(&unsized_cell), [" ", "⋯", " "]);
}

#[test]
fn a_half_sent_picture_is_not_broken_into() {
    let mut store = Store {
        sending: Some(1),
        ..Store::default()
    };
    let mut buffer = row(&format!(" {MARK} "), INK);
    assert_eq!(place(&mut store, &mut buffer, Some(CELL), 0, PAGE), "");
    assert_eq!(buffer.content[1].symbol(), "⋯");
}

/// How strong each dot of text is in `frame`, over black.
fn glow(frame: u32) -> Vec<u8> {
    let mut buffer = row(&format!("{DOTS} on"), INK);
    place(&mut Store::default(), &mut buffer, None, frame, PAGE);
    assert_eq!(symbols(&buffer), ["•", "•", "•", " ", "o", "n"]);
    assert_eq!(buffer.content[4].fg, INK);
    let tone = |cell: &Drawn| match cell.fg {
        Color::Rgb(red, ..) => red,
        other => panic!("{other:?}"),
    };
    buffer.content[..3].iter().map(tone).collect()
}

#[test]
fn dots_of_text_brighten_one_after_the_other() {
    let brightest = |dot: usize| (0..FRAMES).max_by_key(|frame| glow(*frame)[dot]).unwrap();
    assert!(brightest(0) < brightest(1) && brightest(1) < brightest(2));
    assert!(glow(brightest(2))[2] > 190);
    assert_eq!(glow(FRAMES - 1), [70, 70, 70], "and rest together");
}

#[test]
fn without_color_dots_are_dim_or_not() {
    let dim = |frame| {
        let mut buffer = row(DOTS, Color::Reset);
        buffer.content[0].modifier = Modifier::DIM;
        place(&mut Store::default(), &mut buffer, None, frame, None);
        let cells = buffer.content.iter();
        let dims: Vec<_> = cells
            .map(|it| it.modifier.contains(Modifier::DIM))
            .collect();
        dims
    };
    assert_eq!(dim(8), [false, true, true]);
    assert_eq!(dim(FRAMES - 1), [true, true, true]);
}

#[test]
fn a_row_outside_a_buffer_is_lit_too() {
    let style = Style::new().fg(INK);
    let mut line = Line::from(vec![Span::raw(""), Span::styled(DOTS, style), " on".into()]);
    light(&mut line, 8, PAGE);
    let text: String = line.spans.iter().map(|span| &*span.content).collect();
    assert_eq!(text, "••• on");
    assert_ne!(line.spans[1].style, line.spans[2].style);
    light(&mut line, 9, PAGE);
    let mut plain = Line::from(DOTS);
    light(&mut plain, 8, None);
    let dim = |at: usize| plain.spans[at].style.add_modifier.contains(Modifier::DIM);
    assert!(!dim(0) && dim(2));
}

#[test]
fn a_frame_is_three_dots_in_the_middle() {
    for (seat, width) in [(Seat::Both, 60), (Seat::One, 40)] {
        let frame = |at| {
            let png = drawn([9, 9, 9], CELL, seat, at).unwrap();
            image::load_from_memory(&png).unwrap().to_rgba8()
        };
        let rest = frame(FRAMES - 1);
        assert_eq!(rest.dimensions(), (width, 40));
        let inked = |x: u32| (0..40).any(|y| rest.get_pixel(x, y)[3] > 0);
        let edges = (1..width).filter(|x| inked(*x) != inked(x - 1)).count();
        assert_eq!(edges, 6, "three dots with room around each");
        assert!((0..width).all(|x| inked(x) == inked(width - 1 - x)));
        assert_ne!(rest, frame(8), "the first one is up");
    }
}

#[test]
fn a_frame_with_no_mark_costs_nothing() {
    let mut buffer = row("plain", INK);
    assert_eq!(turn(&mut buffer, PAGE), (String::new(), false));
}
