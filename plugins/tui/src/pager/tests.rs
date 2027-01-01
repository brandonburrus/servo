use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::{PageAnswer, PageChoice, PageQuestion, PageRow};

use super::*;

fn palette() -> &'static Palette {
    static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false))
}

/// Press `code`, and read the detail it opens, as the command that shows the page does.
fn press(pager: &mut Pager, code: KeyCode) -> Control {
    match pager.key(Keymap::standard(), KeyEvent::new(code, KeyModifiers::NONE)) {
        Control::Open(row, detail) => {
            pager.read(row, &detail.text());
            Control::Stay
        }
        control => control,
    }
}

fn ctrl(pager: &mut Pager, ch: char) -> Control {
    pager.key(
        Keymap::standard(),
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
    )
}

/// What a frame of `width` by `height` draws the page as, one string a row.
fn frame(pager: &Pager, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
    terminal
        .draw(|frame| draw(frame, frame.area(), pager, palette()))
        .expect("the frame renders");
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect()
}

fn numbered(count: usize) -> String {
    (1..=count)
        .map(|at| format!("line {at}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn reading(count: usize) -> Pager {
    Pager::new(Page::text("System prompt", numbered(count)), 24)
}

fn rows(count: usize) -> Vec<PageRow> {
    (1..=count)
        .map(|at| {
            PageRow::new([
                format!("msg_{at}"),
                "user".to_owned(),
                "a command".to_owned(),
            ])
            .with_detail(format!("record {at}"))
        })
        .collect()
}

fn listing(count: usize) -> Pager {
    Pager::new(
        Page::table("Messages", ["Message", "Role", "Commands"], rows(count)),
        24,
    )
}

/// A character a terminal acts on is spelled and not sent, and the text around
/// it, its lines and its tabs are left as they were.
#[test]
fn a_character_a_terminal_would_act_on_is_spelled_out() {
    let spelled = spell("a\u{1b}[2Jb\u{9b}c\u{202e}d\re\nf\tg");
    assert_eq!(spelled, "a\\u{1b}[2Jb\\u{9b}c\\u{202e}d\\u{d}e\nf\tg");
}

/// A character that draws as nothing is spelled too, so text cannot hide on a page
/// that claims to show it as given: tag characters that spell an instruction, zero
/// width marks, the byte-order mark, a line separator and the Arabic letter mark.
#[test]
fn a_character_that_draws_as_nothing_is_spelled_out() {
    let hidden = "a\u{e0049}\u{e0067}b\u{200b}c\u{2060}d\u{feff}e\u{2028}f\u{61c}g\u{ad}h";
    assert_eq!(
        spell(hidden),
        "a\\u{e0049}\\u{e0067}b\\u{200b}c\\u{2060}d\\u{feff}e\\u{2028}f\\u{61c}g\\u{ad}h"
    );
    // Nothing but the spelled text is left to draw as nothing.
    assert!(spell(hidden).chars().all(|ch| !is_invisible(ch)));
}

#[test]
fn plain_text_and_wide_characters_are_spelled_as_themselves() {
    // An emoji sequence is made with the zero-width joiner and a variation selector,
    // which are drawn as part of it.
    let text = "日本語 and é, a ⏎ and a 🙂 and a 👨\u{200d}👩\u{200d}👧 and ❤\u{fe0f}";
    assert_eq!(spell(text), text);
    assert_eq!(spell(""), "");
}

/// A cell is one line: its breaks and tabs are the space a line has room for.
#[test]
fn a_cell_is_one_line() {
    assert_eq!(one_line("a\nb\tc\u{7}"), "a b c\\u{7}");
}

/// A line breaks after the last space that fits, and a token longer than the
/// width breaks at the width. Nothing is dropped, blank lines included.
#[test]
fn text_wraps_at_a_space_and_at_the_width_and_keeps_every_line() {
    assert_eq!(wrap("one two three", 8), ["one two ", "three"]);
    assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    assert_eq!(wrap("a\n\nb", 8), ["a", "", "b"]);
    assert_eq!(wrap("", 8), [""]);
    assert_eq!(wrap("a\tb", 8), ["a    b"]);
}

/// A variation selector widens the symbol before it, and a line is measured as the
/// renderer measures it: a line of `⚠️` is two cells each, and breaks like it.
#[test]
fn a_wrapped_line_is_measured_as_a_string_so_a_variation_selector_counts() {
    let text = "⚠\u{fe0f}".repeat(5);
    assert_eq!(list::cells("⚠\u{fe0f}"), 2);
    for width in 2..=12 {
        let lines = wrap(&text, width);
        assert_eq!(lines.concat(), text, "width {width}");
        for line in &lines {
            assert!(list::cells(line) <= width, "{line:?} at {width}");
            // The selector never starts a line: it goes with its symbol.
            assert!(!line.starts_with('\u{fe0f}'), "{line:?} at {width}");
        }
    }
}

/// A wide character after a break that kept little of the line is broken before, not
/// squeezed in a cell past the edge.
#[test]
fn a_wide_character_after_a_space_break_is_not_squeezed_past_the_edge() {
    for width in 2..=8 {
        let text = format!(" {}日 {}日日", "a".repeat(width - 1), "b".repeat(width - 1));
        let lines = wrap(&text, width);
        assert_eq!(lines.concat(), text, "width {width}");
        for line in &lines {
            assert!(list::cells(line) <= width, "{line:?} at {width}");
        }
    }
}

/// A very long line wraps whole, and a base with a great many combining marks after
/// it does not make the measure of it quadratic or lose one.
#[test]
fn a_very_long_text_wraps_without_losing_a_character() {
    let long = "word ".repeat(40_000);
    let lines = wrap(&long, 76);
    assert_eq!(lines.concat(), long);
    let marks = format!("e{}", "\u{301}".repeat(100_000));
    assert_eq!(wrap(&marks, 76).concat(), marks);
}

/// The text is whole after it is wrapped, and no line is wider than the room.
#[test]
fn a_wrapped_line_never_outgrows_the_width_or_loses_a_character() {
    let text = "日本語のテキスト and some plain words, with a veryveryverylongtoken inside";
    for width in 1..=40 {
        let lines = wrap(text, width);
        assert_eq!(lines.concat(), text, "width {width}");
        for line in &lines {
            // A wide character is the one thing that may overrun a width of one.
            if width > 1 {
                assert!(list::cells(line) <= width, "{line:?} at {width}");
            }
        }
    }
}

/// Nothing is cut that fits; past that the last column gives up first, then the
/// widest of the others, and the last again only when nothing else can.
#[test]
fn columns_give_up_their_width_last_column_first() {
    assert_eq!(columns_for(&[7, 4, 30], 100), [7, 4, 30], "fits whole");
    // 7 + 4 + 30 + 4 of gaps = 45; five over comes off the last column.
    assert_eq!(columns_for(&[7, 4, 30], 40), [7, 4, 25]);
    // The last column keeps its LAST cells while another can still give some up.
    assert_eq!(columns_for(&[20, 20, 30], 56), [20, 20, 12]);
    // Past that the widest of the others gives one cell at a time, evenly.
    assert_eq!(columns_for(&[20, 10, 30], 40), [14, 10, 12]);
    // A column stops at its floor, and the last one is cut again.
    let tight = columns_for(&[20, 20, 30], 20);
    assert_eq!(tight[0] + tight[1] + tight[2] + 4, 20);
    assert!(tight.iter().all(|width| *width >= 1), "{tight:?}");
}

#[test]
fn a_table_with_one_column_or_none_has_widths_too() {
    assert_eq!(columns_for(&[30], 10), [10]);
    assert_eq!(columns_for(&[], 10), Vec::<usize>::new());
    assert_eq!(columns_for(&[3], 10), [3], "short stays short");
}

/// A row is cut to its columns with the mark, and a short row leaves its cells
/// blank rather than shifting the ones it has.
#[test]
fn a_row_is_padded_to_its_columns_and_cut_with_the_mark() {
    let cells = [
        "msg_12".to_owned(),
        "assistant".to_owned(),
        "ls -la".to_owned(),
    ];
    assert_eq!(joined(&cells, &[6, 9, 6], 40), "msg_12  assistant  ls -la");
    assert_eq!(joined(&cells, &[6, 9, 4], 40), "msg_12  assistant  ls …");
    assert_eq!(
        joined(&cells[..1], &[6, 9, 6], 40).trim_end(),
        "msg_12",
        "a short row leaves the rest of its cells blank"
    );
    assert_eq!(joined(&cells, &[6, 9, 6], 10), "msg_12  a…");
}

/// Down and up move one row and wrap, so a long table is not a dead end; a page
/// and the ends stop where the table does.
#[test]
fn the_cursor_moves_a_row_at_a_time_and_wraps() {
    let mut pager = listing(30);
    frame(&pager, 80, 24);
    press(&mut pager, KeyCode::Down);
    press(&mut pager, KeyCode::Char('j'));
    assert_eq!(pager.cursor.picked, 2);
    press(&mut pager, KeyCode::Up);
    press(&mut pager, KeyCode::Char('k'));
    press(&mut pager, KeyCode::Up);
    assert_eq!(pager.cursor.picked, 29, "up from the first row wraps");
    press(&mut pager, KeyCode::Down);
    assert_eq!(pager.cursor.picked, 0, "down from the last row wraps");
}

#[test]
fn a_page_key_and_the_ends_stop_where_the_table_does() {
    let mut pager = listing(30);
    let shape = pager.measure(Rect::new(0, 0, 80, 22));
    assert_eq!(shape.rows, 19, "22 rows less two edges and the headings");
    press(&mut pager, KeyCode::PageDown);
    assert_eq!(pager.cursor.picked, 18, "a page less the row of overlap");
    ctrl(&mut pager, 'f');
    assert_eq!(pager.cursor.picked, 29, "stops at the last row");
    press(&mut pager, KeyCode::PageDown);
    assert_eq!(pager.cursor.picked, 29);
    ctrl(&mut pager, 'b');
    assert_eq!(pager.cursor.picked, 11);
    press(&mut pager, KeyCode::Home);
    assert_eq!(pager.cursor.picked, 0);
    press(&mut pager, KeyCode::PageUp);
    assert_eq!(pager.cursor.picked, 0, "stops at the first row");
    press(&mut pager, KeyCode::End);
    assert_eq!(pager.cursor.picked, 29);
}

/// The window follows the cursor, so the row it is on is always one of the rows
/// drawn, and the bottom edge says which rows those are.
#[test]
fn the_window_follows_the_cursor_and_the_edge_says_where_it_is() {
    let mut pager = listing(30);
    let drawn = frame(&pager, 80, 12);
    assert!(drawn[0].contains("Messages"), "{drawn:?}");
    assert!(drawn[2].contains("msg_1 "), "{drawn:?}");
    assert!(drawn[11].contains("1–9 of 30"), "{drawn:?}");
    press(&mut pager, KeyCode::End);
    let drawn = frame(&pager, 80, 12);
    assert!(drawn.iter().any(|row| row.contains("msg_30")), "{drawn:?}");
    assert!(drawn[11].contains("22–30 of 30"), "{drawn:?}");
}

/// A resize between a key and the frame that follows pulls the window to the
/// cursor rather than cutting the cursor's row off the bottom.
#[test]
fn a_resize_never_leaves_the_cursor_off_the_page() {
    let mut pager = listing(30);
    frame(&pager, 80, 24);
    press(&mut pager, KeyCode::End);
    let drawn = frame(&pager, 80, 8);
    assert!(drawn.iter().any(|row| row.contains("msg_30")), "{drawn:?}");
    assert!(drawn[7].contains("26–30 of 30"), "{drawn:?}");
}

/// `Enter` and space open a row that has a detail, `Esc` goes back to the table
/// with the cursor where it was, and `Esc` again closes.
#[test]
fn a_row_opens_to_its_detail_and_esc_goes_back_before_it_closes() {
    let mut pager = listing(5);
    frame(&pager, 80, 24);
    press(&mut pager, KeyCode::Down);
    press(&mut pager, KeyCode::Enter);
    assert_eq!(pager.mode(), Mode::Detail);
    assert_eq!(pager.heading(), "Messages · msg_2");
    let drawn = frame(&pager, 80, 24);
    assert!(drawn[1].contains("record 2"), "{drawn:?}");
    assert_eq!(press(&mut pager, KeyCode::Esc), Control::Stay);
    assert_eq!(pager.mode(), Mode::List);
    assert_eq!(pager.cursor.picked, 1, "the cursor is where it was");
    press(&mut pager, KeyCode::Char(' '));
    assert_eq!(pager.mode(), Mode::Detail, "space opens too");
    press(&mut pager, KeyCode::Esc);
    assert_eq!(press(&mut pager, KeyCode::Esc), Control::Close);
}

/// A row with nothing to open does nothing when it is opened, and the table
/// stays as it was.
#[test]
fn a_row_with_no_detail_does_not_open() {
    let mut pager = Pager::new(
        Page::table("Messages", ["Message"], vec![PageRow::new(["msg_1"])]),
        24,
    );
    frame(&pager, 80, 24);
    press(&mut pager, KeyCode::Enter);
    assert_eq!(pager.mode(), Mode::List);
    let mut empty = Pager::new(Page::table("Messages", ["Message"], Vec::new()), 24);
    frame(&empty, 80, 24);
    press(&mut empty, KeyCode::Enter);
    press(&mut empty, KeyCode::Down);
    assert_eq!(
        empty.mode(),
        Mode::List,
        "a table with no rows opens nothing"
    );
}

/// Ctrl-C closes from anywhere, with a detail open or not, and a key the page
/// does not know is not an answer.
#[test]
fn ctrl_c_closes_and_other_keys_are_ignored() {
    let mut pager = listing(3);
    frame(&pager, 80, 24);
    press(&mut pager, KeyCode::Enter);
    assert_eq!(ctrl(&mut pager, 'c'), Control::Close, "from a detail too");
    assert_eq!(press(&mut pager, KeyCode::Char('x')), Control::Stay);
    assert_eq!(press(&mut pager, KeyCode::Tab), Control::Stay);
    let alt = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT);
    assert_eq!(pager.key(Keymap::standard(), alt), Control::Stay);
}

/// A chord is not the plain key: Alt+j and Ctrl+j do not scroll where `j` does.
#[test]
fn a_chord_is_not_the_plain_key() {
    let mut pager = reading(100);
    pager.measure(Rect::new(0, 0, 80, 22));
    press(&mut pager, KeyCode::Char('j'));
    assert_eq!(pager.scroll, 1, "the plain key scrolls");
    for modifier in [KeyModifiers::ALT, KeyModifiers::CONTROL] {
        pager.key(
            Keymap::standard(),
            KeyEvent::new(KeyCode::Char('j'), modifier),
        );
        pager.key(
            Keymap::standard(),
            KeyEvent::new(KeyCode::Char('k'), modifier),
        );
        assert_eq!(pager.scroll, 1, "{modifier:?} did not scroll");
    }
}

/// Text scrolls a line at a time and a page at a time, and stops at both ends.
#[test]
fn text_scrolls_by_line_and_by_page_and_stops_at_the_ends() {
    let mut pager = reading(100);
    let shape = pager.measure(Rect::new(0, 0, 80, 22));
    assert_eq!((shape.rows, shape.furthest), (20, 80));
    press(&mut pager, KeyCode::Up);
    assert_eq!(pager.scroll, 0, "no scrolling above the first line");
    press(&mut pager, KeyCode::Down);
    press(&mut pager, KeyCode::Char('j'));
    assert_eq!(pager.scroll, 2);
    press(&mut pager, KeyCode::Char('k'));
    assert_eq!(pager.scroll, 1);
    press(&mut pager, KeyCode::PageDown);
    assert_eq!(pager.scroll, 20, "a page less the line of overlap");
    press(&mut pager, KeyCode::End);
    assert_eq!(pager.scroll, 80, "the last line is the last row");
    press(&mut pager, KeyCode::Down);
    press(&mut pager, KeyCode::PageDown);
    assert_eq!(pager.scroll, 80, "no scrolling past the end");
    press(&mut pager, KeyCode::PageUp);
    assert_eq!(pager.scroll, 61);
    press(&mut pager, KeyCode::Home);
    assert_eq!(pager.scroll, 0);
}

/// Text that fits has nowhere to scroll to, and `Esc` closes the page of text
/// without a detail to go back from.
#[test]
fn text_that_fits_does_not_scroll_and_esc_closes_it() {
    let mut pager = reading(3);
    pager.measure(Rect::new(0, 0, 80, 22));
    press(&mut pager, KeyCode::Down);
    press(&mut pager, KeyCode::End);
    assert_eq!(pager.scroll, 0);
    assert_eq!(pager.mode(), Mode::Read);
    assert_eq!(press(&mut pager, KeyCode::Esc), Control::Close);
    let drawn = frame(&pager, 80, 12);
    assert!(
        !drawn[11].contains("of 3"),
        "all of it is on show: {drawn:?}"
    );
}

/// A page of text says which lines are on screen once it is longer than the
/// screen, and draws them from where it was scrolled to.
#[test]
fn a_long_text_names_the_lines_in_view() {
    let mut pager = reading(100);
    let drawn = frame(&pager, 80, 12);
    assert!(drawn[1].contains("line 1"), "{drawn:?}");
    assert!(drawn[11].contains("1–10 of 100"), "{drawn:?}");
    press(&mut pager, KeyCode::End);
    let drawn = frame(&pager, 80, 12);
    assert!(drawn[10].contains("line 100"), "{drawn:?}");
    assert!(drawn[11].contains("91–100 of 100"), "{drawn:?}");
}

/// A narrower frame wraps the text into more lines, and a scroll that was valid
/// at the old width is pulled back to the new end rather than drawing nothing.
#[test]
fn a_resize_rewraps_the_text_and_keeps_the_scroll_inside_it() {
    let mut pager = Pager::new(Page::text("Record", "word ".repeat(200)), 24);
    let wide = frame(&pager, 100, 12);
    press(&mut pager, KeyCode::End);
    let narrow = frame(&pager, 30, 12);
    assert!(narrow[1].contains("word"), "{narrow:?}");
    assert!(wide[1].contains("word"), "{wide:?}");
    pager.scroll = 10_000;
    let clamped = frame(&pager, 100, 12);
    assert!(clamped[1].contains("word"), "{clamped:?}");
    assert!(clamped[10].contains("word"), "{clamped:?}");
    assert!(clamped[11].contains(" of "), "{clamped:?}");
}

/// A lazy detail is not built while the table is drawn, is built once when the
/// row opens, and is built again only after it is closed and reopened.
#[test]
fn a_lazy_detail_is_built_only_when_opened_and_kept_while_open() {
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = std::sync::Arc::clone(&reads);
    let row = PageRow::new(["msg_1"]).with_detail_lazy(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        "record 1".to_owned()
    });
    let mut pager = Pager::new(Page::table("Messages", ["Message"], vec![row]), 24);
    let drawn = frame(&pager, 80, 24).join("\n");
    assert!(!drawn.contains("record 1"), "{drawn}");
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    press(&mut pager, KeyCode::Enter);
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
    for _ in 0..2 {
        let drawn = frame(&pager, 80, 24).join("\n");
        assert!(drawn.contains("record 1"), "{drawn}");
    }
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
    press(&mut pager, KeyCode::Esc);
    press(&mut pager, KeyCode::Enter);
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// The text of a detail can be a while in coming, and by then the person may have gone
/// back or on to another row.
#[test]
fn a_detail_that_is_still_read_can_be_left() {
    let mut pager = listing(3);
    frame(&pager, 80, 24);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let Control::Open(0, first) = pager.key(Keymap::standard(), enter) else {
        panic!("the row opens");
    };
    assert_eq!(pager.mode(), Mode::Detail);
    assert_eq!(pager.heading(), "Messages · msg_1");
    assert!(!frame(&pager, 80, 24).join("\n").contains("record"));
    assert_eq!(press(&mut pager, KeyCode::PageDown), Control::Stay);
    assert_eq!(press(&mut pager, KeyCode::Esc), Control::Stay);
    assert_eq!(pager.mode(), Mode::List);

    pager.read(0, &first.text());
    assert_eq!(pager.mode(), Mode::List);
    press(&mut pager, KeyCode::Down);
    assert!(matches!(
        pager.key(Keymap::standard(), enter),
        Control::Open(1, _)
    ));
    pager.read(0, &first.text());
    assert!(!frame(&pager, 80, 24).join("\n").contains("record"));
    pager.read(1, "record 2");
    assert!(frame(&pager, 80, 24)[1].contains("record 2"));
}

/// The text of a detail is drawn as given, with a character a terminal acts on
/// spelled where it stands.
#[test]
fn a_detail_is_drawn_with_its_control_characters_spelled() {
    let row = PageRow::new(["msg_1"]).with_detail("{\"output\":\"\u{1b}[31mred\u{1b}[0m\"}");
    let mut pager = Pager::new(Page::table("Messages", ["Message"], vec![row]), 24);
    frame(&pager, 80, 24);
    press(&mut pager, KeyCode::Enter);
    let drawn = frame(&pager, 80, 24).join("\n");
    assert!(drawn.contains("\\u{1b}[31mred\\u{1b}[0m"), "{drawn}");
    assert!(!drawn.contains('\u{1b}'), "an escape reached the frame");
}

/// The frame is the area's own width and height at every size, and the rows a
/// short body leaves are rows of the box, so there is never an edge with
/// nothing under it.
#[test]
fn every_row_of_the_frame_is_the_areas_own_width() {
    let pagers = [reading(3), reading(100), listing(2), listing(60)];
    for (at, pager) in pagers.iter().enumerate() {
        for width in 12..=100u16 {
            for height in [5u16, 9, 24] {
                let drawn = frame(pager, width, height);
                assert_eq!(drawn.len(), height as usize);
                for row in &drawn {
                    assert_eq!(
                        list::cells(row),
                        width as usize,
                        "pager {at}: {row:?} at {width}x{height}"
                    );
                }
                assert!(drawn[0].starts_with('╭') && drawn[0].ends_with('╮'));
                let last = &drawn[height as usize - 1];
                assert!(last.starts_with('╰') && last.ends_with('╯'), "{last:?}");
            }
        }
    }
}

/// An area with no room for a box draws nothing, and does not panic.
#[test]
fn an_area_too_small_for_a_box_draws_nothing() {
    let pager = reading(3);
    for (width, height) in [(11, 24), (80, 4), (0, 0), (1, 1)] {
        let drawn = frame(&pager, width, height);
        assert!(drawn.iter().all(|row| row.trim().is_empty()), "{drawn:?}");
    }
}

/// A title with a line break in it is one line on the edge.
#[test]
fn a_title_is_one_line_on_the_edge() {
    let pager = Pager::new(Page::text("Two\nlines\u{1b}", "x"), 24);
    assert_eq!(pager.heading(), "Two lines\\u{1b}");
}

/// A short row, an extra cell and a table with no headings are all shapes a
/// command can hand over, and the page draws what it has.
#[test]
fn a_ragged_table_draws_what_it_has() {
    let page = Page::table(
        "Ragged",
        ["A", "B"],
        vec![
            PageRow::new(["only one"]),
            PageRow::new(["a", "b", "an extra cell"]),
        ],
    );
    let drawn = frame(&Pager::new(page, 24), 40, 10).join("\n");
    assert!(drawn.contains("only one"), "{drawn}");
    assert!(!drawn.contains("an extra cell"), "{drawn}");
    let bare = Page::table("Bare", Vec::<String>::new(), vec![PageRow::new(["x"])]);
    let drawn = frame(&Pager::new(bare, 24), 40, 10);
    assert_eq!(drawn.len(), 10, "{drawn:?}");
}

fn of_parts(parts: Vec<PagePart>) -> Pager {
    Pager::new(Page::parts("System prompt", parts), 24)
}

/// A part named `marker` of `count` numbered lines.
fn marked(marker: &str, count: usize) -> PagePart {
    PagePart::Text {
        text: numbered(count),
        marker: Some(marker.to_owned()),
        language: None,
    }
}

/// The rows inside the box, without its edges and the space beside them.
fn inside(pager: &Pager, width: u16, height: u16) -> Vec<String> {
    let drawn = frame(pager, width, height);
    drawn[1..drawn.len() - 1]
        .iter()
        .map(|row| {
            let cells = row.chars().count();
            let inner: String = row.chars().skip(2).take(cells - 4).collect();
            inner.trim_end().to_owned()
        })
        .collect()
}

/// `left` with `marker` at the end of a row of `width` cells.
fn at_right(left: &str, marker: &str, width: usize) -> String {
    let gap = width - left.chars().count() - marker.chars().count();
    format!("{left}{}{marker}", " ".repeat(gap))
}

#[test]
fn a_page_of_parts_draws_lines_across_and_names_each_part_at_the_right() {
    let pager = of_parts(vec![
        PagePart::Note {
            text: "about it".to_owned(),
        },
        PagePart::Rule,
        PagePart::Text {
            text: "You are servo.\n".to_owned(),
            marker: Some("[core.base]".to_owned()),
            language: None,
        },
        PagePart::Text {
            text: "Commands".to_owned(),
            marker: Some("[core.index]".to_owned()),
            language: None,
        },
        PagePart::Rule,
    ]);
    let rule = "─".repeat(30);
    assert_eq!(
        inside(&pager, 34, 8),
        [
            "about it".to_owned(),
            rule.clone(),
            at_right("You are servo.", "[core.base]", 30),
            String::new(),
            at_right("Commands", "[core.index]", 30),
            rule,
        ]
    );
}

/// A first line with no room for the name keeps every cell of its own: the name
/// takes a row above it.
#[test]
fn a_name_with_no_room_on_the_first_row_takes_a_row_above_it() {
    let pager = of_parts(vec![PagePart::Text {
        text: "a line that leaves no room at all".to_owned(),
        marker: Some("[core.base]".to_owned()),
        language: None,
    }]);
    assert_eq!(
        inside(&pager, 34, 5),
        [
            at_right("", "[core.base]", 30),
            "a line that leaves no room at".to_owned(),
            "all".to_owned(),
        ]
    );
}

/// Scrolled into a part, its name holds the top row and hides no line: every line
/// is still reached, the last one included.
#[test]
fn a_part_scrolled_through_keeps_its_name_at_the_top() {
    let mut pager = of_parts(vec![marked("[one]", 3), marked("[two]", 20)]);
    let row = |left: &str, marker: &str| at_right(left, marker, 26);
    let named = |marker: &str| row("", marker);
    assert_eq!(
        inside(&pager, 30, 8),
        [
            row("line 1", "[one]"),
            "line 2".to_owned(),
            "line 3".to_owned(),
            row("line 1", "[two]"),
            "line 2".to_owned(),
            "line 3".to_owned(),
        ]
    );

    press(&mut pager, KeyCode::Down);
    assert_eq!(
        inside(&pager, 30, 8)[..3],
        [named("[one]"), "line 2".to_owned(), "line 3".to_owned()]
    );

    // At a part's own first row there is no held name: the row carries it.
    press(&mut pager, KeyCode::Down);
    press(&mut pager, KeyCode::Down);
    assert_eq!(inside(&pager, 30, 8)[0], row("line 1", "[two]"));

    press(&mut pager, KeyCode::End);
    let end = inside(&pager, 30, 8);
    assert_eq!(end[0], named("[two]"));
    assert_eq!(end[1], "line 16");
    assert_eq!(end[5], "line 20");
    assert!(frame(&pager, 30, 8)[7].contains("19–23 of 23"));

    press(&mut pager, KeyCode::Down);
    assert_eq!(inside(&pager, 30, 8), end, "the end is the end");
}

/// A page key moves a page less one line of overlap, whether or not a name is
/// holding a row.
#[test]
fn a_page_of_parts_moves_a_screen_with_one_line_of_overlap() {
    let mut pager = of_parts(vec![marked("[one]", 3), marked("[two]", 20)]);
    inside(&pager, 30, 8);
    press(&mut pager, KeyCode::PageDown);
    let second = inside(&pager, 30, 8);
    assert_eq!(
        (second[1].as_str(), second[5].as_str()),
        ("line 3", "line 7")
    );
    press(&mut pager, KeyCode::PageDown);
    let third = inside(&pager, 30, 8);
    assert_eq!(
        (third[1].as_str(), third[5].as_str()),
        ("line 7", "line 11")
    );
    press(&mut pager, KeyCode::PageUp);
    assert_eq!(inside(&pager, 30, 8), second);
}

#[test]
fn parts_and_their_names_are_drawn_with_control_characters_spelled() {
    let pager = of_parts(vec![
        PagePart::Text {
            text: "a\u{1b}b".to_owned(),
            marker: Some("[x\u{202e}]".to_owned()),
            language: None,
        },
        PagePart::Note {
            text: "n\u{1b}".to_owned(),
        },
    ]);
    let drawn = inside(&pager, 40, 5);
    assert_eq!(drawn[0], at_right("a\\u{1b}b", "[x\\u{202e}]", 36));
    assert_eq!(drawn[1], "n\\u{1b}");
}

/// What is being read is in the page's ink; the words about it and its names are
/// dimmed, and a line across is faint.
#[test]
fn only_what_is_being_read_is_in_the_pages_own_ink() {
    let pager = of_parts(vec![
        PagePart::Note {
            text: "about".to_owned(),
        },
        PagePart::Rule,
        PagePart::Text {
            text: "read".to_owned(),
            marker: Some("[m]".to_owned()),
            language: None,
        },
    ]);
    let mut terminal = Terminal::new(TestBackend::new(30, 5)).expect("a buffer");
    terminal
        .draw(|frame| draw(frame, frame.area(), &pager, palette()))
        .expect("the frame renders");
    let buffer = terminal.backend().buffer();
    let ink = |x: u16, y: u16| buffer[(x, y)].fg;
    let of = |role| palette().style(role).fg.expect("a colour");
    assert_eq!(ink(2, 1), of(Role::Dim), "words about it");
    assert_eq!(ink(2, 2), of(Role::Faint), "the line across");
    assert_eq!(ink(2, 3), of(Role::Prose), "what is read");
    assert_eq!(ink(25, 3), of(Role::Dim), "its name");
}

/// A name on a row of its own looks like the name held over the text below, so a
/// line step goes past the position under it instead of drawing one screen twice.
#[test]
fn every_line_step_changes_what_is_on_screen() {
    let text = format!("{}\n{}", "x".repeat(24), numbered(20));
    let mut pager = of_parts(vec![
        marked("[one]", 3),
        PagePart::Text {
            text,
            marker: Some("[two]".to_owned()),
            language: None,
        },
    ]);
    let walk = |pager: &mut Pager, code| {
        let mut seen = vec![inside(pager, 30, 8)];
        loop {
            press(pager, code);
            let now = inside(pager, 30, 8);
            if seen.last() == Some(&now) {
                return seen;
            }
            seen.push(now);
        }
    };

    let down = walk(&mut pager, KeyCode::Down);
    let last = down.last().expect("a screen");
    assert_eq!(last[5], "line 20", "{last:?}");

    let mut up = walk(&mut pager, KeyCode::Up);
    up.reverse();
    assert_eq!(up, down, "the way back is the way there");
}

#[test]
fn the_wheel_moves_a_table_a_row_and_stops_at_its_ends() {
    let mut pager = listing(3);
    pager.wheel(false, 2);
    assert_eq!(pager.cursor.picked, 0, "no wrap to the last row");
    pager.wheel(true, 2);
    assert_eq!(pager.cursor.picked, 1);
    pager.wheel(true, 2);
    pager.wheel(true, 2);
    assert_eq!(pager.cursor.picked, 2, "no wrap to the first row");
}

#[test]
fn the_wheel_scrolls_a_page_of_text_within_its_ends() {
    let mut pager = reading(100);
    let _ = frame(&pager, 80, 24);
    pager.wheel(true, 2);
    assert_eq!(pager.scroll, 2);
    pager.wheel(false, 2);
    pager.wheel(false, 2);
    assert_eq!(pager.scroll, 0);
}

#[test]
fn a_click_selects_a_row_of_a_table_then_opens_it() {
    let mut pager = listing(3);
    let clicks = |pager: &mut Pager, words: &str| {
        let (x, y) = crate::app::clicking::tests::place(&frame(pager, 80, 20), words);
        pager.click(x, y)
    };
    assert!(matches!(clicks(&mut pager, "msg_2"), Control::Stay));
    assert_eq!(pager.cursor.picked, 1);
    assert!(matches!(clicks(&mut pager, "Role"), Control::Stay));
    assert_eq!(pager.cursor.picked, 1, "a heading is no row");
    assert!(matches!(clicks(&mut pager, "msg_2"), Control::Open(1, _)));
}

#[test]
fn a_page_says_what_an_action_does_in_the_words_of_its_label() {
    for (label, says) in [
        ("Turn off", "Turning off"),
        ("Remove", "Removing"),
        ("See the changes", "Reading the changes"),
        ("Stop and open", "Stopping"),
        ("Log in again", "Logging in again"),
        ("Use the default", "Using the default"),
        ("Automatic: on", "Automatic: on"),
    ] {
        assert_eq!(doing(label), says, "{label}");
    }
}

#[test]
fn a_page_says_what_it_waits_for_once_that_takes_a_while() {
    let mut pager = reading(3);
    assert!(!pager.spin(0));
    assert!(matches!(
        pager.begin(PageAct::new("save", Vec::new())),
        Control::Act(_)
    ));
    assert_eq!(pager.working(), None);
    assert!(!pager.spin(0));
    pager.waited(NOTICE);
    assert_eq!(pager.working(), Some(WORKING));
    assert!(pager.spin(0));

    // A question is the person's, until it is answered and the wait for the command begins.
    let (to, mut answer) = tokio::sync::oneshot::channel();
    let choices = vec![PageChoice::new("Remove it")];
    pager.ask(PageQuestion::new("Remove?").with_choices(choices), to);
    pager.question_mut().expect("it is up").standing.stand();
    assert_eq!(pager.working(), None);
    assert!(!pager.spin(0));
    press(&mut pager, KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(PageAnswer::Chosen(0)));
    assert!(!pager.spin(0), "the wait begins anew");
    assert!(pager.question.is_some());
    pager.waited(NOTICE);
    assert!(pager.spin(0));
    assert!(pager.question.is_none(), "the page behind it can be used");
}
