use ratatui::layout::Rect;
use ratatui::style::Style;

use super::*;

/// One row holding `text`, every cell of it tagged for `url`.
fn row(text: &str, url: &str) -> Buffer {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 1));
    let tag = tag(url).expect("a clickable target");
    buffer.set_string(0, 0, text, Style::new().underline_color(tag));
    buffer
}

fn symbols(buffer: &Buffer) -> Vec<String> {
    buffer
        .content
        .iter()
        .map(|cell| cell.symbol().to_owned())
        .collect()
}

#[test]
fn a_tagged_cell_is_written_inside_a_link_and_keeps_its_width() {
    let mut buffer = row("a界", "https://example.com/x");
    link(&mut buffer, HashMap::new);

    let linked = &buffer.content[0];
    assert!(
        linked.symbol().starts_with("\u{1b}]8;id="),
        "{:?}",
        linked.symbol()
    );
    assert!(
        linked
            .symbol()
            .contains(";https://example.com/x\u{1b}\\a\u{1b}]8;;")
    );
    assert_eq!(linked.underline_color, Color::Reset);
    assert_eq!(
        linked.diff_option,
        CellDiffOption::ForcedWidth(NonZeroU16::MIN)
    );
    assert!(matches!(
        buffer.content[1].diff_option,
        CellDiffOption::ForcedWidth(width) if width.get() == 2
    ));
    // The cell a wide character covers, and the untouched ones, stay as drawn.
    assert!(symbols(&buffer)[2..].iter().all(|symbol| symbol == " "));
}

#[test]
fn the_cells_of_one_target_share_an_id_and_another_gets_its_own() {
    let id = |url: &str| {
        let mut buffer = row("x", url);
        link(&mut buffer, HashMap::new);
        let symbol = buffer.content[0].symbol().to_owned();
        symbol.split(';').nth(1).expect("an id").to_owned()
    };
    assert_eq!(id("https://one.example"), id("https://one.example"));
    assert_ne!(id("https://one.example"), id("https://two.example"));
}

#[test]
fn only_web_and_mail_targets_are_clickable() {
    for url in ["https://a", "HTTP://a", "mailto:a@b.c"] {
        assert!(tag(url).is_some(), "{url}");
    }
    for url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "vscode://x",
        "relative/path",
        "#anchor",
        "https:no-slashes",
        "",
    ] {
        assert_eq!(tag(url), None, "{url}");
    }
    let long = format!("https://{}", "a".repeat(MAX_TARGET));
    assert_eq!(tag(&long), None);
}

/// Nothing in a target can close the escape early or move the cursor.
#[test]
fn a_target_is_written_in_printable_ascii_alone() {
    let written = target("https://a/\u{1b}\\\u{7}\u{9c} é;b").expect("a target");
    assert_eq!(written, "https://a/%1B\\%07%C2%9C%20%C3%A9;b");
}

#[test]
fn a_colour_that_names_no_target_is_cleared_and_links_nothing() {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
    buffer.set_string(
        0,
        0,
        "ab",
        Style::new().underline_color(Color::Rgb(255, 255, 255)),
    );
    link(&mut buffer, HashMap::new);
    assert_eq!(symbols(&buffer), ["a", "b"]);
    assert!(
        buffer
            .content
            .iter()
            .all(|cell| cell.underline_color == Color::Reset)
    );
}

#[test]
fn a_bare_address_is_found_without_the_sentence_around_it() {
    for (text, expected) in [
        ("https://a.dev/pull/271", vec!["https://a.dev/pull/271"]),
        ("Open HTTPS://a.dev.", vec!["HTTPS://a.dev"]),
        (
            "(see http://localhost:3000/x?a=1&b=2#c), then",
            vec!["http://localhost:3000/x?a=1&b=2#c"],
        ),
        (
            "https://a.dev/Rust_(game) is",
            vec!["https://a.dev/Rust_(game)"],
        ),
        ("[https://a.dev/x_y]: it's", vec!["https://a.dev/x_y"]),
        ("'https://a.dev'!", vec!["https://a.dev"]),
        ("\"https://a.dev\"", vec!["https://a.dev"]),
        (
            "“https://a.dev”、https://b.dev。",
            vec!["https://a.dev", "https://b.dev"],
        ),
        ("https://a.dev/日本 x", vec!["https://a.dev/日本"]),
        (
            "https://a.dev/?to=https://b.dev",
            vec!["https://a.dev/?to=https://b.dev"],
        ),
        ("ssh://a https://b.dev", vec!["https://b.dev"]),
    ] {
        let found: Vec<&str> = addresses(text).into_iter().map(|at| &text[at]).collect();
        assert_eq!(found, expected, "{text}");
    }
}

#[test]
fn nothing_but_a_web_address_is_found() {
    for text in [
        "",
        "://",
        "https://",
        "https:// a.dev",
        "https://...",
        "file:///etc/passwd",
        "git+https://a.dev",
        "xhttps://a.dev",
        "vscode://x",
        "a.dev/x",
        "mailto:a@b.dev",
    ] {
        assert!(addresses(text).is_empty(), "{text}");
    }
}

/// The row that shows a number is kept while the pull request changes, so the frame says how
/// it stands.
#[test]
fn a_number_is_drawn_as_the_frame_knows_it() {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 1));
    for (x, of) in [(0, 312), (4, 999)] {
        let tag = number(of).expect("a tag");
        buffer.set_string(x, 0, format!("#{of}"), Style::new().underline_color(tag));
    }
    let url = "https://github.com/acme/api/pull/312".to_owned();
    let green = Style::new().fg(Color::Green);
    link(&mut buffer, || HashMap::from([(312, (green, url))]));
    let [known, other] = [&buffer.content[1], &buffer.content[5]];
    assert!(
        known
            .symbol()
            .contains(";https://github.com/acme/api/pull/312\u{1b}")
    );
    assert_eq!(known.fg, Color::Green);
    assert!(known.modifier.contains(Modifier::UNDERLINED));
    assert_eq!((other.symbol(), other.fg), ("9", Color::Reset));
    assert_eq!(number(NUMBERED), None);
}
