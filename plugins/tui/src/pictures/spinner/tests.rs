use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::*;

const CELL: Cell = Cell {
    width: 18,
    height: 40,
};
const ACCENT: Color = Color::Rgb(0x49, 0xc0, 0xb6);

fn row(text: &str, width: u16, color: Color) -> Buffer {
    let mut buffer = Buffer::empty(Rect::new(0, 0, width, 1));
    buffer.set_string(0, 0, text, Style::new().fg(color));
    buffer
}

fn marked() -> Buffer {
    row(&format!("{MARK} on"), 4, ACCENT)
}

fn symbols(buffer: &Buffer) -> Vec<&str> {
    buffer.content.iter().map(Drawn::symbol).collect()
}

#[test]
fn a_mark_becomes_the_two_cells_of_a_frame() {
    let mut store = Store::default();
    let mut buffer = marked();
    let (sends, turning) = place(&mut store, &mut buffer, Some(CELL), 2);
    assert!(turning);
    assert_eq!(sends.matches("a=T,U=1,f=100").count(), FRAMES as usize);
    let cells = [
        "\u{10eeee}\u{305}\u{305}",
        "\u{10eeee}\u{305}\u{30d}",
        "o",
        "n",
    ];
    assert_eq!(symbols(&buffer), cells);
    let [_, red, green, blue] = (FIRST + 2).to_be_bytes();
    assert_eq!(buffer.content[0].fg, Color::Rgb(red, green, blue));
    assert_eq!(buffer.content[1].fg, buffer.content[0].fg);
}

#[test]
fn frames_are_sent_once_for_each_colour_and_again_after_a_cleared_screen() {
    let mut store = Store::default();
    place(&mut store, &mut marked(), Some(CELL), 0);
    assert_eq!(place(&mut store, &mut marked(), Some(CELL), 1).0, "");
    let mut other = row(&format!("{MARK} "), 2, Color::Rgb(1, 2, 3));
    let (sends, _) = place(&mut store, &mut other, Some(CELL), 0);
    assert!(
        sends.contains(&format!("i={},", FIRST + FRAMES)),
        "{sends:?}"
    );
    assert_eq!(
        store.spins.deletes().matches("a=d").count(),
        2 * FRAMES as usize
    );
    store.forget();
    assert_eq!(store.spins.deletes(), "");
    assert!(!place(&mut store, &mut marked(), Some(CELL), 0).0.is_empty());
}

#[test]
fn a_mark_with_no_image_is_a_wedge() {
    let no_blank = row(&format!("{MARK}x"), 2, ACCENT);
    let row_end = row(&MARK.to_string(), 1, ACCENT);
    let no_colour = row(&format!("{MARK} "), 2, Color::Cyan);
    for mut buffer in [no_blank, row_end, no_colour] {
        let (sends, turning) = place(&mut Store::default(), &mut buffer, Some(CELL), 0);
        assert_eq!((sends.as_str(), turning), ("", false));
        assert_eq!(buffer.content[0].symbol(), "◜");
    }
    let mut unsized_cell = marked();
    place(&mut Store::default(), &mut unsized_cell, None, FRAMES - 1);
    assert_eq!(unsized_cell.content[0].symbol(), "◟");
}

#[test]
fn a_half_sent_picture_is_not_broken_into() {
    let mut store = Store {
        sending: Some(1),
        ..Store::default()
    };
    let mut buffer = marked();
    assert_eq!(
        place(&mut store, &mut buffer, Some(CELL), 0),
        (String::new(), false)
    );
    assert_eq!(buffer.content[0].symbol(), "◜");
}

#[test]
fn a_frame_is_an_arc_on_the_first_cell() {
    let png = drawn([0x49, 0xc0, 0xb6], CELL, 0).unwrap();
    let frame = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(frame.dimensions(), (36, 40));
    let inked: Vec<_> = frame.enumerate_pixels().filter(|p| p.2[3] > 0).collect();
    assert!(!inked.is_empty());
    // A third of a turn from the left: the upper left of the circle, and no more.
    assert!(
        inked.iter().all(|&(x, y, _)| x < 18 && y <= 22),
        "{inked:?}"
    );
    assert_ne!(png, drawn([0x49, 0xc0, 0xb6], CELL, 7).unwrap());
}

#[test]
fn a_frame_with_no_mark_costs_nothing() {
    let mut buffer = row("plain", 5, ACCENT);
    assert_eq!(turn(&mut buffer), (String::new(), false));
}
