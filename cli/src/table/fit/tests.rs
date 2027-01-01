use servo_agent_plugin_sdk::palette::{Palette, Theme};

use super::super::column;
use super::*;

const ID: &str = "01MAXKBAACBVE75WSB88DFFFAX";

fn sessions() -> (Vec<Column>, Vec<Vec<String>>) {
    let columns = vec![
        column("LAST", Gives::Nothing),
        column("DIR", Gives::Start),
        column("BRANCH", Gives::End).extra(),
        column("TITLE", Gives::Title),
        column("ID", Gives::Id),
    ];
    let row = [
        "2026-12-28 05:53",
        "/home/user/demo/checkout-service",
        "fix/idempotency-keys-on-retry",
        "Retry failed webhooks with the same idempotency key",
        ID,
    ];
    (columns, vec![row.map(str::to_owned).to_vec()])
}

fn at(width: Option<usize>) -> String {
    let (columns, rows) = sessions();
    table(columns, rows, width, &Ink::plain_text())
}

#[test]
fn a_table_that_goes_to_no_terminal_is_whole() {
    let text = at(None);
    assert!(text.contains("the same idempotency key") && text.contains(ID));
    assert_eq!(text, at(Some(500)));
}

#[test]
fn no_line_is_wider_than_the_terminal() {
    for width in 40..200 {
        for line in at(Some(width)).lines() {
            assert!(line.width() <= width, "{width}: {line}");
        }
    }
}

#[test]
fn a_column_it_can_do_without_goes_first_and_is_named() {
    assert_eq!(
        at(Some(80)),
        "LAST              DIR                 TITLE                         ID\n\
         2026-12-28 05:53  \u{2026}/checkout-service  Retry failed webhooks with\u{2026}   01MAXKBAACBV\n\n\
         Not shown at this width: BRANCH. --json has everything.\n"
    );
    let wide = at(Some(120));
    assert!(
        wide.contains("BRANCH") && !wide.contains("Not shown"),
        "{wide}"
    );
}

#[test]
fn an_id_is_whole_once_everything_else_is() {
    let columns = || vec![column("TITLE", Gives::Title), column("ID", Gives::Id)];
    let rows = || vec![vec!["t".repeat(30), ID.to_owned()]];
    let at = |width| table(columns(), rows(), Some(width), &Ink::plain_text());
    assert!(at(58).contains(ID));
    let short = at(57);
    assert!(
        !short.contains(ID) && short.contains(&ID[..SHORT_ID]),
        "{short}"
    );
}

#[test]
fn a_row_becomes_a_block_where_no_table_fits() {
    let text = at(Some(40));
    assert_eq!(
        text,
        "LAST   2026-12-28 05:53\n\
         DIR    /home/user/demo/checkout-service\n\
         TITLE  Retry failed webhooks with the\n\
         \x20      same idempotency key\n\
         ID     01MAXKBAACBVE75WSB88DFFFAX\n\n\
         Not shown at this width: BRANCH. --json\nhas everything.\n"
    );
}

#[test]
fn a_cell_that_wraps_goes_on_below_itself() {
    let columns = vec![column("KEY", Gives::Nothing), column("VALUE", Gives::Wraps)];
    let rows = vec![vec!["a".to_owned(), "one two three four".to_owned()]];
    assert_eq!(
        table(columns, rows, Some(17), &Ink::plain_text()),
        "KEY  VALUE\na    one two\n     three four\n"
    );
}

#[test]
fn a_description_ends_after_two_lines() {
    let cell = "one two three four five six";
    let two = |width| shown(cell, Gives::TwoLines, width);
    assert_eq!(two(9), ["one two", "three\u{2026}"]);
    assert_eq!(two(14), ["one two three", "four five six"]);
}

#[test]
fn a_wide_character_takes_two_cells() {
    assert_eq!(head("\u{65e5}\u{672c}\u{8a9e}", 5), "\u{65e5}\u{672c}");
    assert_eq!(tail("\u{65e5}\u{672c}\u{8a9e}", 3), "\u{8a9e}");
    assert_eq!(
        wrapped("\u{65e5}\u{672c}\u{8a9e}", 4),
        ["\u{65e5}\u{672c}", "\u{8a9e}"]
    );
}

/// The widths are taken before the color, which has none.
#[test]
fn a_cell_keeps_its_role_when_it_is_cut() {
    let ink = Ink::of(Palette::new(Theme::dark(), false, false));
    let rows = vec![vec![(Role::Accent, "a title that is too long".to_owned())]];
    let text = table(vec![column("TITLE", Gives::Title)], rows, Some(12), &ink);
    assert_eq!(
        text,
        "\x1b[37mTITLE\x1b[0m\n\x1b[36ma title tha\u{2026}\x1b[0m\n"
    );
}

#[test]
fn below_a_heading_there_are_headers_only_in_blocks() {
    let shown = |width| {
        let (columns, rows) = sessions();
        laid_out(columns, rows, width, false, &Ink::plain_text())
    };
    let whole = at(None);
    let (headers, below) = whole.split_once('\n').expect("a line of headers");
    assert_eq!(shown(None), below);
    let first = headers.split("  ").next().expect("a header");
    assert!(shown(Some(20)).starts_with(first));
}
