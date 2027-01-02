use super::*;
use crate::app::log::Dice;
use ratatui::style::Color;
use servo_agent_plugin_sdk::palette::Role;

/// One palette for every test: what a line says does not depend on the
/// terminal it will be said on, and a test that checks a hue checks the hue
/// a dark 24-bit terminal gets.
fn palette() -> &'static servo_agent_plugin_sdk::palette::Palette {
    static ONCE: OnceLock<servo_agent_plugin_sdk::palette::Palette> = OnceLock::new();
    ONCE.get_or_init(|| {
        servo_agent_plugin_sdk::palette::Palette::new(
            servo_agent_plugin_sdk::palette::Theme::dark(),
            true,
            false,
        )
    })
}

/// The render every layout test wants: the palette is the frame's problem.
fn render(text: &str, width: usize) -> Vec<Line<'static>> {
    super::render(text, width, Chrome::new(palette()))
}

/// The frame's chrome, resolved the way a dark 24-bit terminal resolves it.
fn chrome() -> Chrome {
    Chrome::new(palette())
}

fn display_width(text: &str) -> usize {
    width_of(std::iter::once(text))
}

fn text(lines: &[Line<'static>]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// The highlighter is handed one line at a time, so it uses the set built for
/// that. The set built for whole newline-terminated files reads each missing
/// newline as a scope that has not ended, and a line comment left open colours
/// the code under it.
#[test]
fn a_line_comment_does_not_colour_the_line_after_it() {
    let lines = highlight("// note\nlet x = 1;", "javascript", chrome());
    let colour = |line: &Vec<Span<'static>>, of: &str| {
        line.iter()
            .find(|span| span.content.contains(of))
            .and_then(|span| span.style.fg)
    };
    let comment = colour(&lines[0], "//").expect("the comment is coloured");
    let code = colour(&lines[1], "let").expect("the code under it is coloured");
    assert_ne!(
        comment, code,
        "the code under a comment is not comment-coloured"
    );
}

/// The scheme is the author's editor, not a stock theme: a keyword is its
/// own violet-pink and italic, a string is red. A regression to a bundled
/// theme fails this on the first token.
#[test]
fn a_fenced_block_is_highlighted_in_the_neonchalk_groups() {
    let lines = highlight("let s = \"hi\"; // note", "rust", chrome());
    let find = |of: &str| {
        lines[0]
            .iter()
            .find(|span| span.content.contains(of))
            .unwrap_or_else(|| panic!("`{of}` is on the line"))
    };
    let keyword = find("let").style;
    let string = find("hi").style;
    let comment = find("note").style;
    assert_eq!(keyword.fg, Some(Color::Rgb(0xda, 0x0c, 0xaa)), "keyword");
    assert_eq!(string.fg, Some(Color::Rgb(0xe8, 0x21, 0x2f)), "string");
    assert_eq!(comment.fg, Some(Color::Rgb(0x41, 0xb6, 0x45)), "comment");
    assert!(
        keyword.add_modifier.contains(Modifier::ITALIC),
        "the scheme carries its keyword weight as an attribute, which is the\
             only half that survives a terminal with no colour"
    );
    assert_ne!(keyword, string);
}

/// A snippet's hues are the active theme's: a keyword in the light
/// high-contrast theme is that theme's keyword tone, in the same highlighter's
/// classification as the dark one, and on a terminal with sixteen colours it is
/// the slot the keyword belongs to.
#[test]
fn a_snippet_is_drawn_in_the_tones_of_the_theme() {
    let keyword = |palette: servo_agent_plugin_sdk::palette::Palette| {
        let lines = highlight("let s = 1;", "rust", Chrome::new(&palette));
        lines[0]
            .iter()
            .find(|span| span.content.contains("let"))
            .expect("the keyword is on the line")
            .style
    };
    let theme =
        |name: &str| servo_agent_plugin_sdk::palette::Theme::builtin(name).expect("a built-in");
    let exact = keyword(servo_agent_plugin_sdk::palette::Palette::new(
        theme("light-high-contrast"),
        true,
        false,
    ));
    assert_eq!(exact.fg, Some(Color::Rgb(0xa2, 0x06, 0x7e)));
    assert!(exact.add_modifier.contains(Modifier::ITALIC));
    let slots = keyword(servo_agent_plugin_sdk::palette::Palette::new(
        theme("dark"),
        false,
        false,
    ));
    assert_eq!(
        slots.fg,
        Some(Color::Magenta),
        "a slot, not a guess at a tone"
    );
    let ansi = keyword(servo_agent_plugin_sdk::palette::Palette::new(
        theme("ansi"),
        true,
        false,
    ));
    assert_eq!(
        ansi.fg,
        Some(Color::Magenta),
        "ansi never asks for an exact tone"
    );
}

/// A frame with no colour keeps the scheme's attributes, because an italic
/// keyword is still a keyword when the hue is gone.
#[test]
fn a_block_in_a_frame_without_colour_keeps_the_attributes() {
    let plain = Chrome::new(&servo_agent_plugin_sdk::palette::Palette::new(
        servo_agent_plugin_sdk::palette::Theme::dark(),
        false,
        true,
    ));
    let lines = highlight("let s = 1;", "rust", plain);
    let keyword = lines[0]
        .iter()
        .find(|span| span.content.contains("let"))
        .expect("the keyword is on the line");
    assert_eq!(keyword.style.fg, None, "no hue is asked for");
    assert!(keyword.style.add_modifier.contains(Modifier::ITALIC));
}

/// A fence on paper is drawn in the scheme's hues brought down to read
/// against the page. Its unlabelled case is the one that has no language to
/// hand it a colour, so it takes the prose tone — which on the dark scheme is
/// a near-white and on paper has to be ink.
#[test]
fn a_block_on_paper_is_drawn_in_ink() {
    let paper = Chrome::new(&servo_agent_plugin_sdk::palette::Palette::new(
        servo_agent_plugin_sdk::palette::Theme::builtin("light").expect("a built-in"),
        true,
        false,
    ));
    let lines = highlight("echo plain", "", paper);
    let span = lines[0].first().expect("the line has text");
    let fg = span.style.fg.expect("a coloured frame asks for a hue");
    let luminance = match fg {
        ratatui::style::Color::Rgb(r, g, b) => {
            let channel = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
        }
        other => panic!("a snippet is drawn in 24-bit colour, not {other:?}"),
    };
    // `#201d26` is the dark ink on paper, so a tone that reads on paper is far
    // above it: the defect was a near-white landing here instead.
    assert!(
        luminance > 0.05,
        "the prose tone holds {luminance:.3} of luminance, which is white-on-white"
    );
}

/// Ending an inner emphasis puts back the one it was nested in, so the rest
/// of a bold run stays bold.
#[test]
fn an_inner_emphasis_does_not_end_the_bold_around_it() {
    let lines = render("**bold *italic* still bold**", 80);
    let spans: Vec<&Span<'static>> = lines.iter().flat_map(|line| line.spans.iter()).collect();
    let said: String = spans.iter().map(|span| span.content.as_ref()).collect();
    assert_eq!(said, "bold italic still bold");
    let last = spans.last().expect("the run ends in a span");
    assert!(
        last.style.add_modifier.contains(Modifier::BOLD),
        "the run after the inner emphasis is still bold"
    );
    let italic = spans
        .iter()
        .find(|span| span.content.as_ref() == "italic")
        .expect("the emphasis is a span of its own");
    assert!(
        italic.style.add_modifier.contains(Modifier::ITALIC),
        "the emphasis is italic"
    );
}

/// A style change is not a break in the word it happens in: `abcdef` written
/// half in bold is one word, so a row too narrow for it moves the whole word
/// rather than folding it at the seam.
#[test]
fn a_word_carries_on_across_the_style_it_changes_in() {
    assert_eq!(text(&render("go abc**def**", 8)), ["go", "abcdef"]);
    // Where it does not fit either, it still breaks by cell, and each row
    // keeps the style its own cells were written in.
    let lines = render("**abcdef**ghij", 6);
    assert_eq!(text(&lines), ["abcdef", "ghij"]);
    // A word whose style changes early is still one word: it breaks where
    // the plain text of it would, not where the room the styled part left
    // behind happens to end.
    assert_eq!(
        text(&render("**ab**cdefghijklmnop", 6)),
        text(&render("abcdefghijklmnop", 6))
    );
    let bold = |line: &Line<'static>| {
        line.spans
            .first()
            .map(|span| span.style.add_modifier.contains(Modifier::BOLD))
    };
    assert_eq!(bold(&lines[0]), Some(true));
    assert_eq!(bold(&lines[1]), Some(false));
}

/// A word that fills the row exactly is the last thing on it: the space after
/// it is the gap to the next word, not a row of its own to wrap onto.
#[test]
fn an_exact_fit_word_does_not_wrap_on_its_own_space() {
    assert_eq!(text(&render("hello world", 5)), ["hello", "world"]);
    assert_eq!(text(&render("ab cd", 2)), ["ab", "cd"]);
    // Spaces inside a code block are literal and stay where they were typed.
    assert_eq!(
        text(&render("```\na  b\n```\n", 10)),
        ["╭────────╮", "│ a  b   │", "╰────────╯"]
    );
}

/// A hard break is a line break inside one block, so the line it starts is
/// drawn where the one before it was: a quoted line's break does not leave
/// the quote, and an item's continuation stays under its text.
#[test]
fn a_hard_break_keeps_the_line_it_breaks_out_of() {
    assert_eq!(
        text(&render("> first  \n> second", 80)),
        ["│ first", "│ second"]
    );
    assert_eq!(
        text(&render("- a\n  - one  \n  two", 80)),
        ["• a", "  • one", "    two"]
    );
}

/// Code is cells, not words: a run of spaces in it is the text, so a wrap
/// neither drops one nor turns one into a gap, and the rows after the first
/// keep the block's margin -- the indent is the line's, not its text's.
#[test]
fn a_fenced_block_wraps_its_cells_and_keeps_its_margin() {
    assert_eq!(
        text(&render("```\nabcdefghij\n```\n", 10)),
        ["╭────────╮", "│ abcdef │", "│ ghij   │", "╰────────╯"]
    );
    let rows: Vec<String> = render("```\na  b\n```\n", 4)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    assert!(
        rows.iter().all(|row| display_width(row) <= 4),
        "no row is drawn past its width: {rows:?}"
    );
    let said: String = rows.join("\n");
    assert_eq!(
        said, "a  b",
        "a box too narrow to draw is plain code: {rows:?}"
    );
}

/// A fenced block is drawn as an outlined box whose language sits in the
/// top border at the right, interrupting it, and whose border is half the
/// prompt field's opacity: the field's dim role taken down with DIM.
#[test]
fn a_fenced_block_is_outlined_with_its_language_in_the_top_border() {
    let lines = render("```rust\nfn main() {}\n```\n", 30);
    let rows = text(&lines);
    assert_eq!(rows[0], format!("╭{} rust ─╮", "─".repeat(21)), "{rows:?}");
    assert_eq!(rows.last().unwrap(), &format!("╰{}╯", "─".repeat(28)));
    let border = span_of(&lines, "╭");
    assert_eq!(border.style.fg, hue(Role::Dim));
    assert!(
        border.style.add_modifier.contains(Modifier::DIM),
        "the outline is dimmer than the prompt field"
    );
    let label = span_of(&lines, "rust");
    assert_eq!(label.style.fg, hue(Role::Dim));
    assert!(!label.style.add_modifier.contains(Modifier::DIM));

    // A label longer than the room left in the border is clipped, and one
    // that would leave no dash on the left is dropped rather than crowding
    // the corner.
    let clipped = text(&render("```javascript\nx\n```\n", 10));
    assert_eq!(clipped[0], "╭─ java ─╮", "{clipped:?}");
    let too_narrow = text(&render("```rust\nx\n```\n", 5));
    assert_eq!(too_narrow[0], "╭───╮", "{too_narrow:?}");
}

/// An empty fenced block still has an outline; it has no rows between the
/// top and bottom rules.
#[test]
fn an_empty_fenced_block_is_only_its_outline() {
    assert_eq!(
        text(&render("```\n```\n", 10)),
        ["╭────────╮", "╰────────╯"]
    );
}

/// Task items show a checkmark when done and a hollow circle when not, in
/// place of the bullet.
#[test]
fn a_task_list_uses_check_and_circle_glyphs() {
    let lines = render("- [x] done\n- [ ] todo\n", 80);
    assert_eq!(text(&lines), ["✓ done", "○ todo"]);
    assert_eq!(span_of(&lines, "✓").style.fg, hue(Role::Accent));
    assert_eq!(span_of(&lines, "○").style.fg, hue(Role::Dim));
}

/// An indent wider than the row leaves no cell for the text, so the indent
/// gives way: a nested item a reader can read beats a nesting they cannot.
#[test]
fn an_indent_too_wide_for_the_row_gives_way() {
    let rows = wrap(
        vec![Logical {
            indent: MAX_INDENT,
            spans: vec![Span::raw("a b")],
            literal: false,
            hangs: None,
        }],
        10,
    );
    let drawn: Vec<String> = rows
        .iter()
        .map(|row| row.spans.iter().map(|span| span.content.as_ref()).collect())
        .collect();
    assert_eq!(drawn, ["         a", "         b"]);
    for row in &drawn {
        assert!(
            display_width(row) <= 10,
            "no row is drawn past its width: {row:?}"
        );
    }
}

/// A table's cells need a gap between them and its rows a line of their
/// own, or the cells of a row read as one run of text.
///
/// The gap is the column's: the second column starts at the same cell on
/// every row, which is the whole of what a table says that prose does not.
#[test]
fn a_table_keeps_its_rows_and_its_cells_apart() {
    let lines = text(&render("| a | b |\n| - | - |\n| 1 | two |\n", 11));
    assert_eq!(
        lines,
        [
            "╭───┬─────╮",
            "│ a │ b   │",
            "├───┼─────┤",
            "│ 1 │ two │",
            "╰───┴─────╯",
        ]
    );
}

/// A table is as wide as its cells need, and a right margin keeps its frame off the edge while
/// leaving prose's room alone.
#[test]
fn a_table_is_as_wide_as_its_cells_and_honours_a_right_margin() {
    let rows = text(&render("| a | b |\n| - | - |\n| 1 | two |\n", 20));
    assert_eq!(
        rows,
        [
            "╭───┬─────╮",
            "│ a │ b   │",
            "├───┼─────┤",
            "│ 1 │ two │",
            "╰───┴─────╯",
        ],
        "{rows:?}"
    );
    let rows = text(&render_with_margin(
        "| a | b |\n| - | - |\n| 1 | two hundred |\n",
        20,
        chrome(),
        3,
    ));
    assert_eq!(
        rows,
        [
            "╭───┬───────────╮",
            "│ a │ b         │",
            "├───┼───────────┤",
            "│ 1 │ two       │",
            "│   │ hundred   │",
            "╰───┴───────────╯",
        ],
        "{rows:?}"
    );
    assert!(rows.iter().all(|row| display_width(row) == 17));
    let prose = text(&render_with_margin(&"x".repeat(20), 20, chrome(), 3));
    assert_eq!(display_width(&prose[0]), 20);
}

/// A tight nested list breaks where each item starts and indents the first
/// row of one, so a child reads under its parent rather than beside it.
#[test]
fn a_tight_nested_list_indents_its_children() {
    let lines = text(&render("- parent\n  - child\n", 80));
    assert_eq!(lines, ["• parent", "  • child"]);
}

/// A quote is not a paragraph: its spine is drawn at the indent its depth
/// sets, and nested quotes add a spine of their own.
#[test]
fn a_quote_is_indented_by_its_depth() {
    let lines = text(&render("plain\n\n> quoted\n>\n> > nested\n", 80));
    assert_eq!(lines, ["plain", "", "│ quoted", "│", "│ │ nested"]);
}

/// A quote's spine is the faint rule, and only its prose turns italic: code
/// and metadata inside it keep their own faces.
#[test]
fn a_quote_sets_its_prose_in_italic_and_leaves_the_rest_alone() {
    let lines = render("> prose and `code` and [a link](https://x)\n", 80);
    let spine = span_of(&lines, "│");
    assert_eq!(spine.style.fg, hue(Role::Faint));
    assert!(!spine.style.add_modifier.contains(Modifier::ITALIC));
    let prose = span_of(&lines, "prose");
    assert_eq!(prose.style.fg, None);
    assert!(prose.style.add_modifier.contains(Modifier::ITALIC));
    let code = span_of(&lines, "code");
    assert_eq!(code.style.fg, hue(Role::Accent));
    assert!(!code.style.add_modifier.contains(Modifier::ITALIC));
    let target = span_of(&lines, "(https://x)");
    assert_eq!(target.style.fg, hue(Role::Dim));
    assert!(!target.style.add_modifier.contains(Modifier::ITALIC));
}

/// A blank line inside a fenced block is one of its lines, not spacing.
#[test]
fn a_blank_line_is_kept_inside_a_code_block() {
    let lines = text(&render("```\na\n\nb\n```\n", 10));
    assert_eq!(
        lines,
        [
            "╭────────╮",
            "│ a      │",
            "│        │",
            "│ b      │",
            "╰────────╯"
        ]
    );
}

/// The span that says `needle`, with the style it carries the first time.
fn span_of<'a>(lines: &'a [Line<'static>], needle: &str) -> &'a Span<'static> {
    lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .find(|span| span.content == needle)
        .unwrap_or_else(|| {
            let said: Vec<&str> = lines
                .iter()
                .flat_map(|line| line.spans.iter())
                .map(|span| span.content.as_ref())
                .collect();
            panic!("no span saying {needle:?} in {said:?}")
        })
}

fn hue(role: Role) -> Option<Color> {
    palette().style(role).fg
}

/// What an inline code span takes after its name is dim: the name is typed,
/// the placeholder stands for what is typed after it, so only the name is
/// the accent.
#[test]
fn an_arguments_placeholder_is_dim_where_the_name_is_the_accent() {
    let lines = render("`/resume [session-id]`", 80);
    let said: String = lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(said, "/resume [session-id]");
    assert_eq!(span_of(&lines, "/resume").style.fg, hue(Role::Accent));
    assert_eq!(
        span_of(&lines, "[session-id]").style.fg,
        hue(Role::Dim),
        "the placeholder is machinery rather than something to type"
    );
    // Code that is not a name and a placeholder keeps its accent whole.
    for code in ["arr[0]", "grep [a-z] out"] {
        let lines = render(&format!("`{code}`"), 80);
        for span in lines.iter().flat_map(|line| line.spans.iter()) {
            assert_eq!(span.style.fg, hue(Role::Accent), "{}", span.content);
        }
    }
}

/// A reply's furniture is the surface's furniture: every piece of chrome
/// asks the palette for a role rather than picking a colour.
#[test]
fn a_replys_chrome_is_drawn_in_the_palettes_roles() {
    let lines = render(
        "# title\n\n## section\n\n- one\n\n> quoted\n\nsee [the spec](spec/index.md) and `x`\n",
        80,
    );
    assert_eq!(span_of(&lines, "title").style.fg, hue(Role::Steer));
    assert_eq!(span_of(&lines, "section").style.fg, hue(Role::Heading));
    assert_eq!(span_of(&lines, "•").style.fg, hue(Role::Dim));
    assert_eq!(span_of(&lines, "x").style.fg, hue(Role::Accent));
    assert_eq!(
        span_of(&lines, "(spec/index.md)").style.fg,
        hue(Role::Dim),
        "a link's target is metadata"
    );
    let quoted = span_of(&lines, "quoted").style;
    assert_eq!(quoted.fg, None, "quoted prose draws in the terminal's ink");
    assert!(
        quoted.add_modifier.contains(Modifier::ITALIC),
        "quoted prose is set in italic"
    );
}

/// An ordered list counts its own items, and an indented block is code
/// without a fence and keeps its cells the same way.
#[test]
fn an_ordered_list_numbers_its_items_and_an_indented_block_is_literal() {
    assert_eq!(
        text(&render("1. first\n2. second\n", 80)),
        ["1. first", "2. second"],
        "a numbered item says its own number"
    );
    // The number counts the items rather than reading the source's: a list
    // written `1.` twice is still numbered in order.
    assert_eq!(
        text(&render("1. first\n1. second\n3. third\n", 80)),
        ["1. first", "2. second", "3. third"]
    );
    let code = text(&render("text\n\n    a  b\n", 10));
    assert_eq!(
        code,
        ["text", "", "╭────────╮", "│ a  b   │", "╰────────╯"],
        "the indented block is drawn as a code box"
    );
}

/// Strikethrough is a modifier and nothing else: a struck word is one run of
/// text, so the run after it is not struck.
#[test]
fn a_struck_run_is_marked_through_and_the_run_after_it_is_not() {
    let lines = render("~~gone~~ and kept", 80);
    let struck = span_of(&lines, "gone");
    assert!(
        struck.style.add_modifier.contains(Modifier::CROSSED_OUT),
        "the struck run is struck"
    );
    assert!(
        !span_of(&lines, "kept")
            .style
            .add_modifier
            .contains(Modifier::CROSSED_OUT),
        "the run after it is not"
    );
}

/// An image cannot be drawn, so it is named and its source is said dim: the
/// reader still learns the reply had one.
#[test]
fn an_image_says_what_it_is_and_where_it_is() {
    let lines = render("see ![a chart](chart.png) here", 80);
    let said = text(&lines).join("\n");
    assert_eq!(said, "see a chart (chart.png) here");
    assert_eq!(
        span_of(&lines, "(chart.png)").style.fg,
        hue(Role::Dim),
        "a thing that was not drawn is metadata"
    );
}

/// One break is a space and two are a line, because that is the difference the
/// markdown made; a rule across the page is drawn as one.
#[test]
fn a_soft_break_joins_and_a_hard_break_breaks() {
    assert_eq!(text(&render("one\ntwo", 80)), ["one two"]);
    assert_eq!(text(&render("one  \ntwo", 80)), ["one", "two"]);
    let ruled = text(&render("above\n\n---\n\nbelow", 80));
    assert!(
        ruled.iter().any(|line| line == &"─".repeat(40)),
        "the rule is drawn across the page: {ruled:?}"
    );
    assert!(
        ruled.iter().any(|line| line == "above") && ruled.iter().any(|line| line == "below"),
        "the rule did not swallow the text around it: {ruled:?}"
    );
}

/// Raw HTML is not rendered, so it is shown as it was written rather than
/// dropped: a reply that says `<br>` said something.
#[test]
fn markup_is_shown_as_it_was_written() {
    let said = text(&render("a <b>bold</b> word", 80)).join("\n");
    assert_eq!(said, "a <b>bold</b> word");
}

/// The top heading is underlined as well as bold, which is what tells it from
/// the levels under it.
#[test]
fn the_top_heading_is_underlined_and_the_levels_below_are_not() {
    let lines = render("# Title\n\n## Section\n", 80);
    let title = span_of(&lines, "Title").style;
    let section = span_of(&lines, "Section").style;
    assert!(title.add_modifier.contains(Modifier::UNDERLINED));
    assert!(title.add_modifier.contains(Modifier::BOLD));
    assert!(section.add_modifier.contains(Modifier::BOLD));
    assert!(!section.add_modifier.contains(Modifier::UNDERLINED));
}

/// Headings alternate blue and green down the levels, and none carries a
/// hash on the page: the colour and weight are the hierarchy.
#[test]
fn heading_levels_alternate_blue_and_green_without_hashes() {
    let lines = render("# One\n\n## Two\n\n### Three\n\n#### Four\n", 80);
    assert_eq!(text(&lines), ["One", "", "Two", "", "Three", "", "Four"]);
    for (title, role) in [
        ("One", Role::Steer),
        ("Two", Role::Heading),
        ("Three", Role::Steer),
        ("Four", Role::Heading),
    ] {
        assert_eq!(span_of(&lines, title).style.fg, hue(role), "{title}");
    }
}

/// A table can say it has no headers: GFM wants a header row, so the row is
/// written as empty cells, and drawing it would leave a row of gaps above a
/// table that is all body.
#[test]
fn a_table_with_an_empty_header_draws_no_header_row() {
    let lines = render("| | |\n| - | - |\n| `/help` | say what |\n", 20);
    let said = text(&lines);
    assert_eq!(
        said,
        [
            "╭───────┬──────────╮",
            "│ /help │ say what │",
            "╰───────┴──────────╯",
        ],
        "{said:?}"
    );
}

/// A table is a rounded grid whose header row is bold and whose body rows
/// are not.
#[test]
fn a_table_aligns_its_columns_and_bolds_the_header() {
    let lines = render("| name | cost |\n| - | - |\n| a | two |\n", 15);
    assert_eq!(
        text(&lines),
        [
            "╭──────┬──────╮",
            "│ name │ cost │",
            "├──────┼──────┤",
            "│ a    │ two  │",
            "╰──────┴──────╯",
        ]
    );
    assert!(
        span_of(&lines, "name")
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert!(
        !span_of(&lines, "a")
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
}

/// Formatting nest inside a table cell as it does in a paragraph: a bold
/// code span keeps its weight and hue, and a code span used as link text keeps
/// the underline as well as its hue.
#[test]
fn nested_formatting_survives_in_table_cells() {
    let lines = render(
        "| **`name`** | **[link](u)** | [`code`](u) |\n| - | - | - |\n| **`body`** | **<b>tag</b>** | ~~gone~~ |\n",
        80,
    );
    let header_code = span_of(&lines, "name");
    assert_eq!(header_code.style.fg, Some(Color::Rgb(0x49, 0xc0, 0xb6)));
    assert!(header_code.style.add_modifier.contains(Modifier::BOLD));
    let header_link = span_of(&lines, "link");
    assert!(header_link.style.add_modifier.contains(Modifier::BOLD));
    assert!(
        header_link
            .style
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    let link_code = span_of(&lines, "code");
    assert_eq!(link_code.style.fg, Some(Color::Rgb(0x49, 0xc0, 0xb6)));
    assert!(link_code.style.add_modifier.contains(Modifier::UNDERLINED));
    let body_code = span_of(&lines, "body");
    assert_eq!(body_code.style.fg, Some(Color::Rgb(0x49, 0xc0, 0xb6)));
    assert!(body_code.style.add_modifier.contains(Modifier::BOLD));
    let tag = span_of(&lines, "<b>");
    assert!(tag.style.add_modifier.contains(Modifier::BOLD));
    let gone = span_of(&lines, "gone");
    assert!(gone.style.add_modifier.contains(Modifier::CROSSED_OUT));
}

/// A hard break inside bold text keeps the bold on the line it breaks to, and
/// inline HTML nested in emphasis keeps its emphasis.
#[test]
fn nested_formatting_survives_a_hard_break_and_inline_html() {
    let lines = render("**bold\\\nnext**\n\n**<b>tag</b>**", 80);
    assert_eq!(text(&lines), ["bold", "next", "", "<b>tag</b>"]);
    assert!(
        span_of(&lines, "next")
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
    let tag = span_of(&lines, "<b>");
    assert!(tag.style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(tag.style.fg, hue(Role::Dim));
}

/// Column alignment pads each cell on the side its rule asks for.
#[test]
fn a_table_honours_left_center_and_right_alignment() {
    let lines = render(
        "| left | center | right |\n| :--- | :---: | ---: |\n| a | b | c |\n",
        25,
    );
    assert_eq!(
        text(&lines),
        [
            "╭──────┬────────┬───────╮",
            "│ left │ center │ right │",
            "├──────┼────────┼───────┤",
            "│ a    │   b    │     c │",
            "╰──────┴────────┴───────╯",
        ]
    );
}

/// Every column starts where the widest row of the columns before it ends, so
/// a cell is measured from its own row rather than from how far the row had
/// reached: a third column whose row narrows in the middle still lines up with
/// the third column of a row that widens there.
#[test]
fn a_table_lines_up_a_column_after_a_cell_that_changed_width() {
    let lines = render(
        "| a | b | c |\n| - | - | - |\n| aaaa | b | c |\n| a | bbbb | c |\n",
        19,
    );
    assert_eq!(
        text(&lines),
        [
            "╭──────┬──────┬───╮",
            "│ a    │ b    │ c │",
            "├──────┼──────┼───┤",
            "│ aaaa │ b    │ c │",
            "│ a    │ bbbb │ c │",
            "╰──────┴──────┴───╯",
        ]
    );
}

/// A row too wide for the terminal breaks, and what is left of it goes on
/// under the cell it broke in: a summary wraps in its own column instead of
/// running back under the names, which is the shape `/help` is drawn in.
#[test]
fn a_table_row_that_wraps_goes_on_under_the_cell_it_broke_in() {
    let lines = render(
        "| command | description |\n| - | - |\n| `/new` | Start a new session |\n| `/resume` | Resume a session, the list of which is drawn beside it |\n",
        30,
    );
    assert_eq!(
        text(&lines),
        [
            "╭─────────┬──────────────────╮",
            "│ command │ description      │",
            "├─────────┼──────────────────┤",
            "│ /new    │ Start a new      │",
            "│         │ session          │",
            "│ /resume │ Resume a         │",
            "│         │ session, the     │",
            "│         │ list of which is │",
            "│         │ drawn beside it  │",
            "╰─────────┴──────────────────╯",
        ]
    );
}

/// A table wider than the terminal shrinks its widest columns until the
/// grid fits, then wraps each cell in its own column so the rows stay within
/// the margin.
#[test]
fn a_table_column_past_the_edge_wraps_at_the_margin() {
    let table = "| command | description |\n| - | - |\n| `/a-command-with-a-long-name` | Start a session |\n";
    let rows = text(&render(table, 30));
    assert_eq!(
        rows,
        [
            "╭─────────────┬──────────────╮",
            "│ command     │ description  │",
            "├─────────────┼──────────────┤",
            "│ /a-command- │ Start a      │",
            "│ with-a-long │ session      │",
            "│ -name       │              │",
            "╰─────────────┴──────────────╯",
        ],
        "{rows:?}"
    );
    let rows = text(&render(table, 40));
    assert_eq!(
        rows,
        [
            "╭────────────────────┬─────────────────╮",
            "│ command            │ description     │",
            "├────────────────────┼─────────────────┤",
            "│ /a-command-with-a- │ Start a session │",
            "│ long-name          │                 │",
            "╰────────────────────┴─────────────────╯",
        ],
        "{rows:?}"
    );
}
/// Combining marks have no display width, so a cell wrap keeps one with the
/// character it modifies rather than moving it to a row of its own.
#[test]
fn a_combining_mark_stays_with_its_base_character_when_code_wraps() {
    let rows = text(&render("```\nabcdef\u{0301}\n```\n", 10));
    assert_eq!(
        rows,
        ["╭────────╮", "│ abcdef\u{0301} │", "╰────────╯"],
        "{rows:?}"
    );
}

/// Quote italics belong to prose by role, not to whatever happened to have no
/// foreground colour: a no-colour frame still leaves code, HTML and
/// placeholders upright like a coloured one does.
#[test]
fn a_quote_keeps_code_html_and_placeholders_out_of_italics_without_colour() {
    let plain = Chrome::new(&servo_agent_plugin_sdk::palette::Palette::new(
        servo_agent_plugin_sdk::palette::Theme::dark(),
        false,
        true,
    ));
    let lines = super::render(
        "> prose and `code` and <b>tag</b> and `/run [arg]`\n",
        80,
        plain,
    );
    let style_of = |needle: &str| {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains(needle))
            .unwrap_or_else(|| panic!("no span containing {needle:?}"))
            .style
    };
    assert!(style_of("prose").add_modifier.contains(Modifier::ITALIC));
    for needle in ["code", "<b>", "/run", "[arg]"] {
        assert!(
            !style_of(needle).add_modifier.contains(Modifier::ITALIC),
            "{needle:?} keeps its role face without colour"
        );
    }
}

/// A hard break inside a link label or image alt split its container rather
/// than turning into a space, and the target still follows the last line.
#[test]
fn a_hard_break_inside_a_link_or_image_keeps_both_lines() {
    let lines = render("[first\\\nsecond](https://x)", 80);
    assert_eq!(text(&lines), ["first", "second (https://x)"]);
    assert!(
        span_of(&lines, "first")
            .style
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    assert!(
        span_of(&lines, "second")
            .style
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    assert_eq!(span_of(&lines, "(https://x)").style.fg, hue(Role::Dim));

    let alt = render("![first\\\nsecond](chart.png)", 80);
    assert_eq!(text(&alt), ["first", "second (chart.png)"]);
}

/// A quote at a margin too narrow for its indent and two-cell spine collapses
/// its furniture until the prose still has a cell to sit in.
#[test]
fn a_quote_collapses_its_furniture_when_the_margin_is_too_narrow() {
    let rows = text(&render("> > nested", 4));
    assert_eq!(
        rows,
        ["│ │n", "│ │e", "│ │s", "│ │t", "│ │e", "│ │d"],
        "{rows:?}"
    );
    for row in &rows {
        assert!(
            display_width(row) <= 4,
            "no row is drawn past its width: {row:?}"
        );
    }
    let list_quote = text(&render("- > quoted", 4));
    for row in &list_quote {
        assert!(
            display_width(row) <= 4,
            "no row is drawn past its width: {row:?}"
        );
    }
}

/// A list item whose first block is not a paragraph still says it is an item:
/// a heading takes the marker inline, and a structural block follows a marker
/// row of its own.
#[test]
fn a_list_item_starting_with_a_non_paragraph_keeps_its_marker() {
    assert_eq!(text(&render("1. # First", 80)), ["1. First"]);
    assert_eq!(
        text(&render("- > quoted", 80)),
        ["•", "  │ quoted"],
        "a quote starts on the row after the marker"
    );
    let code = text(&render("- ```\n  let x = 1;\n  ```", 30));
    assert_eq!(code[0], "•");
    assert!(code[1].starts_with("  ╭"), "{code:?}");
    assert!(
        code.iter().any(|row| row.contains("let x = 1;")),
        "{code:?}"
    );
    assert_eq!(text(&render("- - child", 80)), ["•", "  • child"]);
}

/// A table whose border grid cannot fit its minimum width falls back to a
/// borderless layout, and to stacked cells when even that cannot fit.
#[test]
fn a_table_too_narrow_for_borders_falls_back_without_clipping() {
    let lines = render("| a | b |\n| - | - |\n| 1 | two |\n", 8);
    assert_eq!(text(&lines), ["a  b", "1  two"]);
    for line in &lines {
        let row: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            display_width(&row) <= 8,
            "no row is drawn past its width: {row:?}"
        );
    }

    let stacked = render(
        "| a | b | c | d |\n| - | - | - | - |\n| 1 | 2 | 3 | 4 |\n",
        5,
    );
    let rows = text(&stacked);
    assert_eq!(
        rows,
        ["a", "b", "c", "d", "", "1", "2", "3", "4"],
        "{rows:?}"
    );
    for line in &stacked {
        let row: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            display_width(&row) <= 5,
            "no row is drawn past its width: {row:?}"
        );
    }
}

/// Appending to a document through the cache must produce the same rows, span
/// for span, as rendering the whole document from scratch at each step.
#[test]
fn the_incremental_cache_matches_a_full_render_at_every_growth_step() {
    let documents = [
        "one paragraph that grows with words\n\nsecond paragraph grows too\n\nand a third\n",
        "# Heading\n\n- item one\n- item two grows\n\n> a quote grows here\n",
        "Before.\n\n> [!WARNING]\n> An alert grows here.\n\nAfter.\n",
        "Before the fence.\n\n```rust\nfn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n```\n\nAfter the fence grows.\n",
        "Intro\n\n~~~\nplain text\nmore plain text\n~~~\n\nTail\n",
        "A paragraph.\n\n    indented code\n    second line\n\n1. first\n2. second\n",
        "Use [a link][ref].\n\n[ref]: https://example.com\n\nAfter.\n",
        "Some text\n\n<div>\nhtml\n</div>\n\nAfter html.\n",
        "| a | b |\n| - | - |\n| 1 | 2 |\n\nAfter table.\n",
        "Claimed[^1].\n\n[^1]: Source.\n\nAfter the note.\n",
        "Intro.\n\n````\nfirst\n```` not the end\nlast\n````\n\n```\nmore\n```\nend\n",
    ];
    let chrome = chrome();
    let base = Style::new().add_modifier(Modifier::ITALIC);
    for document in documents {
        for width in [2, 5, 12, 40] {
            let mut cache = MarkdownCache::default();
            let mut grown = String::new();
            for ch in document.chars() {
                grown.push(ch);
                let expected = render_styled(&grown, width, chrome, base, 0);
                let actual = cache.render(&grown, width, chrome, base, 0);
                assert_eq!(
                    actual,
                    expected.as_slice(),
                    "document={document:?} width={width} prefix={grown:?}"
                );
            }
        }
    }
}

/// Once a top-level block is followed by a blank line, appending another block
/// keeps the cached prefix and parses only the tail. A fenced block keeps its
/// highlighter and highlights only the lines that arrived.
#[test]
fn the_incremental_cache_keeps_stable_prefix_and_open_fence_work() {
    let chrome = chrome();
    let base = Style::new();
    let mut cache = MarkdownCache::default();
    let first = "first paragraph\n\nsecond paragraph\n\n";
    let _ = cache.render(first, 40, chrome, base, 0);
    let state = cache.state.as_ref().expect("state");
    let first_prefix = state.prefix_end;
    assert!(first_prefix > 0, "a stable prefix was kept");
    let _before = state.parsed_bytes;

    let second = format!("{first}third paragraph\n");
    let _ = cache.render(&second, 40, chrome, base, 0);
    let state = cache.state.as_ref().expect("state");
    assert_eq!(
        state.prefix_end,
        first.len(),
        "the blank-ended block became stable"
    );
    let settled = state.settled;
    let prefix_end = state.prefix_end;
    let before = state.parsed_bytes;

    let third = format!("{second}fourth paragraph\n");
    let _ = cache.render(&third, 40, chrome, base, 0);
    let state = cache.state.as_ref().expect("state");
    assert_eq!(state.settled, settled);
    assert_eq!(state.prefix_end, prefix_end);
    assert!(
        state.parsed_bytes - before <= 2 * (third.len() - prefix_end),
        "only the tail was parsed again"
    );

    let mut fence = String::from("Intro.\n\n```rust\n");
    for index in 0..300 {
        fence.push_str(&format!("let value_{index} = {index};\n"));
    }
    let _ = cache.render(&fence, 40, chrome, base, 0);
    let state = cache.state.as_ref().expect("state");
    let open = state.fence.as_ref().expect("open fence cache");
    let before = open.highlighted;
    let body_before = open.body.len();
    assert_eq!(before, 300);
    let prefix = state.prefix_end;

    let grown = format!("{fence}let added = 1;\nlet also = 2;\n");
    let _ = cache.render(&grown, 40, chrome, base, 0);
    let state = cache.state.as_ref().expect("state");
    let open = state.fence.as_ref().expect("open fence cache");
    assert_eq!(
        state.prefix_end, prefix,
        "the fence did not move the prefix"
    );
    assert_eq!(
        open.highlighted - before,
        2,
        "only the new lines were highlighted"
    );
    assert_eq!(
        open.body.len(),
        body_before + 2,
        "the cached rows grew by the two lines"
    );

    let wrong_width = cache.render(&grown, 30, chrome, base, 0);
    assert_eq!(
        wrong_width,
        render_styled(&grown, 30, chrome, base, 0).as_slice()
    );
}

/// Inline code in the shortcut list reads as what each gesture is: `@` is a
/// mention, `!` a shell command, `/` the accent, and a key chord is green with
/// its `+` and `/` left in the prose ink.
#[test]
fn shortcut_keys_are_coloured_by_what_they_do() {
    let lines = render(
        "`@` mentions, `!` shell, `/` commands, `Ctrl+E` edit, `Up / Down` move",
        120,
    );
    let style_of = |text: &str| {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content == text)
            .unwrap_or_else(|| panic!("no span {text:?}: {lines:#?}"))
            .style
    };
    let chrome = chrome();
    assert_eq!(style_of("@").fg, chrome.steer.fg);
    assert_eq!(style_of("!").fg, chrome.shell.fg);
    assert_eq!(style_of("/").fg, chrome.accent.fg);
    assert_eq!(style_of("Ctrl").fg, chrome.key.fg);
    assert_eq!(style_of("E").fg, chrome.key.fg);
    assert_eq!(style_of("+").fg, chrome.prose.fg);
    assert_eq!(style_of("Up").fg, chrome.key.fg);
    assert_eq!(style_of("Down").fg, chrome.key.fg);
}

/// A definition is drawn under its mark, and the text after it is still there: a
/// parser that stopped at the definition's end would cut the reply short.
#[test]
fn footnotes_keep_the_reply_after_their_definitions() {
    let said = text(&render(
        "A claim[^1] and another[^note].\n\n\
         [^1]: The first source.\n\
         [^note]: A second, with a list:\n\n    - one\n\n\
         The reply goes on.\n",
        60,
    ));
    assert_eq!(
        said,
        [
            "A claim[1] and another[note].",
            "",
            "[1] The first source.",
            "[note] A second, with a list:",
            "       • one",
            "",
            "The reply goes on.",
        ]
    );
}

/// A quote's parser has to end at the quote, not at a definition inside it.
#[test]
fn a_footnote_inside_a_quote_stays_inside_it() {
    let said = text(&render("> quoted[^1]\n>\n> [^1]: inside\n\nafter", 40));
    assert_eq!(said, ["│ quoted[1]", "│", "│ [1] inside", "", "after"]);
}

/// A reference with no definition is what was written.
#[test]
fn a_footnote_reference_with_no_definition_stays_as_typed() {
    assert_eq!(text(&render("see[^9] here", 40)), ["see[^9] here"]);
}

/// A reply still arriving draws what the whole reply draws, whatever byte the
/// definition has reached.
#[test]
fn a_streamed_footnote_ends_up_drawn_as_the_whole_reply_is() {
    let reply = "First[^a].\n\nSecond.\n\n[^a]: Note.\n\nThird.\n";
    let mut cache = MarkdownCache::default();
    let mut last = Vec::new();
    for end in 1..=reply.len() {
        last = text(cache.render(&reply[..end], 40, chrome(), Style::new(), 0));
    }
    assert_eq!(last, text(&render(reply, 40)));
    assert!(last.contains(&"Third.".to_owned()), "{last:?}");
}

/// A reply that ends on its definition has no newline to finish that line, and
/// the reference above it is drawn all the same.
#[test]
fn a_streamed_definition_with_no_newline_after_it_still_marks_its_reference() {
    let reply = "Claim.[^1]\n\nMore.\n\n[^1]: Source.";
    let mut cache = MarkdownCache::default();
    let mut last = Vec::new();
    for end in 1..=reply.len() {
        last = text(cache.render(&reply[..end], 40, chrome(), Style::new(), 0));
    }
    assert_eq!(last, text(&render(reply, 40)));
    assert_eq!(last[0], "Claim.[1]", "{last:?}");
}

/// The text of a link and the address beside it are both clickable, on every row
/// they wrap over, and nothing else is.
#[test]
fn a_web_links_words_and_address_are_tagged_across_a_wrap() {
    let lines = render(
        "See [the long reference manual](https://example.com/manual) today.",
        20,
    );
    let tagged: Vec<String> = lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter(|span| span.style.underline_color.is_some())
        .map(|span| span.content.trim().to_owned())
        .filter(|words| !words.is_empty())
        .collect();
    let joined = tagged.concat().replace(' ', "");
    assert_eq!(joined, "thelongreferencemanual(https://example.com/manual)");
    assert!(lines.len() > 2, "it wrapped: {:?}", text(&lines));
}

#[test]
fn a_link_in_a_table_is_tagged_and_a_local_one_is_not() {
    let tagged = |markdown: &str| {
        render(markdown, 60)
            .iter()
            .flat_map(|line| &line.spans)
            .any(|span| span.style.underline_color.is_some())
    };
    assert!(tagged("| a |\n| - |\n| <https://example.com> |\n"));
    assert!(tagged("[mail](mailto:a@example.com)"));
    for plain in [
        "[file](file:///etc/hosts)",
        "[rel](docs/a.md)",
        "`https://example.com`",
        "```\nhttps://example.com\n```",
        "[https://example.com](docs/a.md)",
    ] {
        assert!(!tagged(plain), "{plain}");
    }
}

/// An address written out is one link, whatever style it is in and however many
/// rows it takes, and the sentence around it is not.
#[test]
fn a_bare_address_is_clickable_in_any_style_and_across_a_wrap() {
    let address = "https://example.com/some_long_path/pull/271";
    for reply in [
        format!("It is open: {address}."),
        format!("It is open: **{address}**"),
        format!("~~*{address}*~~, done"),
        format!("# Now {address}"),
        format!("- item ({address})"),
        format!("> {address}, quoted"),
        format!("| a |\n| - |\n| **{address}** |\n"),
    ] {
        for width in [20, 80] {
            let lines = render(&reply, width);
            let mut tags = Vec::new();
            let mut words = String::new();
            for span in lines.iter().flat_map(|line| &line.spans) {
                if let Some(tag) = span.style.underline_color {
                    assert!(span.style.add_modifier.contains(Modifier::UNDERLINED));
                    tags.push(tag);
                    words.push_str(span.content.trim());
                }
            }
            tags.dedup();
            assert_eq!(words, address, "{reply} at {width}");
            assert_eq!(tags, [crate::links::tag(address).expect("a tag")]);
        }
    }
}

const DIAGRAM: &str = "```mermaid\nflowchart LR\n  A[Owner] --> B[Surface]\n```";

fn is_drawn(lines: &[Line<'static>]) -> bool {
    let all = text(lines).join("\n");
    all.contains("Owner") && !all.contains("flowchart")
}

#[test]
fn a_mermaid_fence_is_drawn_in_place_of_its_source_wherever_it_sits() {
    let quoted = DIAGRAM.replace('\n', "\n> ");
    let listed = DIAGRAM.replace('\n', "\n  ");
    for reply in [
        DIAGRAM.to_owned(),
        format!("Like so:\n{DIAGRAM}\n\nThat is all."),
        format!("> {quoted}"),
        format!("- {listed}"),
        DIAGRAM.replace("```", "~~~"),
    ] {
        let lines = render(&reply, 60);

        assert!(is_drawn(&lines), "{reply}\n{:#?}", text(&lines));
    }
}

#[test]
fn a_diagram_that_cannot_be_drawn_keeps_its_outline_and_source() {
    let reply = "```mermaid\nflowchart TD\n  A[unclosed --> B\n```";

    let rows = text(&render(reply, 60));

    assert!(rows[0].starts_with('╭') && rows[0].contains("mermaid"));
    assert!(rows.iter().any(|row| row.contains("flowchart TD")));
}

#[test]
fn a_fence_still_open_shows_its_source_until_it_closes() {
    for before in ["", "Like so:\n", "> ", "- "] {
        let open = format!("{before}```mermaid\n  flowchart LR\n  A[Owner] --> B[Surface]\n");
        let open = match before {
            "> " => open.trim_end().replace('\n', "\n> "),
            "- " => open.trim_end().replace('\n', "\n  "),
            _ => open,
        };

        let rows = text(&render(&open, 60)).join("\n");

        assert!(rows.contains("flowchart LR"), "{before:?}\n{rows}");
    }
}

#[test]
fn a_streamed_diagram_is_drawn_when_its_fence_closes() {
    for before in ["", "Like so:\n"] {
        let reply = format!("{before}{DIAGRAM}\n");
        let mut cache = MarkdownCache::default();
        for (at, _) in reply.char_indices().skip(before.len() + 12) {
            let so_far = &reply[..at];
            if so_far.trim_end().ends_with("```") && so_far.matches("```").count() == 2 {
                break;
            }
            let lines = cache.render(so_far, 60, chrome(), Style::new(), 0);
            assert!(!is_drawn(lines), "drawn early at {so_far:?}");
        }

        let lines = cache.render(&reply, 60, chrome(), Style::new(), 0);

        assert!(is_drawn(lines), "{:#?}", text(lines));
    }
}

#[test]
fn a_diagram_takes_the_same_rows_with_and_without_its_colours() {
    let plain = Chrome {
        unhighlighted: true,
        ..chrome().monochrome()
    };

    assert_eq!(
        text(&super::render(DIAGRAM, 60, plain)),
        text(&render(DIAGRAM, 60))
    );
}

#[test]
fn a_diagram_has_the_tone_of_each_part_and_none_without_colour() {
    let source = "```mermaid\nflowchart LR\n  A[Push] --> B{Pass?}\n```";
    let tone = |lines: &[Line<'static>], words: &str| {
        lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content.contains(words))
            .expect("the words")
            .style
    };

    let lines = render(source, 60);
    assert_eq!(tone(&lines, "Push"), chrome().steer);
    assert_eq!(tone(&lines, "Pass?"), chrome().warn);
    assert_eq!(tone(&lines, "▶"), chrome().dim);

    let plain = super::render(source, 60, chrome().monochrome());
    assert_eq!(tone(&plain, "Pass?"), Style::new());
}

#[test]
fn a_bar_under_another_of_its_tone_is_a_little_darker_where_the_terminal_can_show_it() {
    let source = "```mermaid\nsankey\na,b,5\na,c,5\n```";
    let bars = |chrome: Chrome| -> Vec<Option<Color>> {
        let lines = super::render(source, 60, chrome);
        let spans = lines.iter().flat_map(|line| &line.spans);
        spans
            .filter(|span| span.content.contains('█'))
            .map(|span| span.style.fg)
            .collect()
    };

    let exact = bars(chrome());
    assert_eq!(exact[0], chrome().steer.fg);
    assert_ne!(exact[0], exact[1]);
    let slots = Chrome {
        steer: Style::new().fg(Color::LightBlue),
        ..chrome()
    };
    assert_eq!(bars(slots), [Some(Color::LightBlue); 2]);
}

/// Lines that mean something else depending on what is around them.
fn mixed_document(dice: &mut Dice) -> String {
    let few = [
        "- one\n",
        "- two **bold** words that wrap\n",
        "* star\n",
        "1. first\n",
        "2. second\n",
        "7) paren\n",
        "- [ ] open\n",
        "- [x] done\n",
        "-\n",
        "  more of it\n",
        "  - nested\n",
        "    - deeper\n",
        "   1. numbered\n",
        "\n",
        "\n",
        "  \n",
        "text\n",
        "another line of text\n",
        "# Heading\n",
        "---\n",
        "===\n",
        "> quote\n",
        "> - in a quote\n",
        "```rust\n",
        "```\n",
        "  ```\n",
        "    code\n",
        "\tcode\n",
        "| a | b |\n",
        "| - | -: |\n",
        "| 1 | 2 |\n",
        "| `wide cell` | and more words in it |\n",
        "| short |\n",
        "a | b\n",
        "--|--\n",
        "|\n",
        "<div>\n",
        "</div>\n",
        "<!-- note\n",
        "-->\n",
        "a <b>c</b>\n",
        "[link](https://example.com)\n",
    ];
    // Most documents stay with a few kinds of line, so that lists and tables grow long.
    let mut kinds: Vec<&str> = (0..2 + dice.roll(5))
        .map(|_| few[dice.roll(few.len())])
        .collect();
    kinds.push("- item\n");
    if dice.one_in(3) {
        kinds.extend(["| 1 | 2 |\n", "| x | long words |\n"]);
    }
    let mut document = String::new();
    if dice.one_in(3) {
        document.push_str("| a | b |\n| - | - |\n");
    }
    for _ in 0..4 + dice.roll(20) {
        document.push_str(kinds[dice.roll(kinds.len())]);
    }
    if dice.one_in(12) {
        let definitions = ["\n[link]: https://example.com\n", "\n[^1]: Note.\n"];
        document.push_str(definitions[dice.roll(2)]);
        document.push_str("\nsee [link] and [^1]\n");
    }
    document
}

#[test]
fn a_reply_that_grows_in_pieces_is_drawn_as_the_whole_one_is() {
    let chrome = chrome();
    for seed in 1..=150 {
        let mut dice = Dice::new(seed);
        let document = mixed_document(&mut dice);
        let width = [4, 12, 24, 60][dice.roll(4)];
        let margin = dice.roll(2);
        let most = [1, 6, 40][dice.roll(3)];
        let mut cache = MarkdownCache::default();
        let mut end = 0;
        while end < document.len() {
            end = (end + 1 + dice.roll(most)).min(document.len());
            let grown = &document[..end];
            let whole = render_styled(grown, width, chrome, Style::new(), margin);
            let drawn = cache.render(grown, width, chrome, Style::new(), margin);
            assert_eq!(
                text(drawn),
                text(&whole),
                "seed {seed}, width {width}, prefix {grown:?}"
            );
            assert_eq!(drawn, whole, "seed {seed}, width {width}, prefix {grown:?}");
        }
    }
}

/// What a plugin knows is in its own colors and says what it is. A block that is not closed
/// yet, or that the plugin does not repeat letter by letter, is drawn as any other.
#[test]
fn a_block_that_a_plugin_knows_has_its_colors() {
    crate::snippets::testing::know_plans();
    let lines = render("```markdown\nplan b\ngo\n```\n", 30);
    let rows = text(&lines);
    assert_eq!(rows[0], format!("╭{} workflow ─╮", "─".repeat(17)));
    assert_eq!(rows.len(), 4);
    let label = span_of(&lines, "workflow");
    assert_eq!(label.style.fg, hue(Role::Workflow));
    let name = span_of(&lines, "b");
    assert_eq!(name.style.fg, hue(Role::Workflow));
    assert!(name.style.add_modifier.contains(Modifier::BOLD));
    assert_eq!(span_of(&lines, "go").style.fg, hue(Role::Steer));

    for other in [
        "```markdown\nplan b\nlost\n```\n",
        "```markdown\nplans\n```\n",
    ] {
        assert!(
            text(&render(other, 30))[0].contains(" markdown "),
            "{other}"
        );
    }
    let calm = Chrome {
        unhighlighted: true,
        ..chrome()
    };
    let calm = super::render("```markdown\nplan b\ngo\n```\n", 30, calm);
    assert_eq!(calm.len(), lines.len(), "it is measured as it is drawn");
}

#[test]
fn a_tab_is_four_cells_wherever_it_is_written() {
    let lines = text(&render("a\tb\n\n```go\n\treturn\n```", 40));
    assert_eq!(lines[0], "a    b");
    assert!(
        lines.iter().any(|line| line.contains("    return")),
        "{lines:?}"
    );
}

/// Each level of a quote, a list or a mark is one more call deep, so there is a bound.
#[test]
fn what_nests_past_the_bound_is_drawn_without_a_call_for_each_level() {
    let lists = (0..3_000).map(|at| format!("{}- x\n", "  ".repeat(at.min(60))));
    for source in [
        format!("{} word", ">".repeat(20_000)),
        format!("{}word", "- ".repeat(5_000)),
        lists.collect(),
        format!("{}word{}", "*_".repeat(3_000), "_*".repeat(3_000)),
    ] {
        let lines = text(&render(&source, 80));
        assert!(
            lines.iter().any(|line| line.contains(['w', 'x'])),
            "{lines:?}"
        );
    }
}

/// An emoji sequence is one symbol two cells wide, and a row is padded for that.
#[test]
fn a_table_keeps_its_edge_beside_an_emoji_sequence() {
    let source = "| a | b |\n|---|---|\n| \u{26a0}\u{fe0f} | \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} |\n| cc | d |";
    let lines = text(&render(source, 40));
    let widths: Vec<usize> = lines
        .iter()
        .filter(|line| !line.is_empty())
        .map(|line| Line::from(line.as_str()).width())
        .collect();
    assert!(widths.windows(2).all(|two| two[0] == two[1]), "{lines:?}");
}

#[test]
fn a_question_keeps_its_line_breaks_outside_of_code() {
    let kept = with_line_breaks("One\ntwo\n\n| a |\n|---|\n```sh\nx\ny\n```\nend\nit");
    assert_eq!(
        kept,
        "One  \ntwo\n\n| a |\n|---|\n```sh\nx\ny\n```\nend  \nit"
    );
}

/// GitHub's five alerts have their name over what they say, in a tone of their own that
/// the spine has too, and nobody is quoted, so the prose stands upright.
#[test]
fn an_alert_has_its_name_and_a_tone() {
    let chrome = chrome();
    for (mark, name, tone) in [
        ("NOTE", "Note", chrome.steer),
        ("tip", "Tip", chrome.heading),
        ("IMPORTANT", "Important", chrome.agent),
        ("WARNING", "Warning", chrome.warn),
        ("CAUTION", "Caution", chrome.alert),
    ] {
        let lines = render(&format!("> [!{mark}]\n> Mind *this*.\n>\n> - one\n"), 80);
        assert_eq!(
            text(&lines),
            [
                format!("│ {name}"),
                "│ Mind this.".into(),
                "│".into(),
                "│ • one".into()
            ]
        );
        let title = span_of(&lines, name).style;
        assert_eq!(title.fg, tone.fg);
        assert!(title.add_modifier.contains(Modifier::BOLD));
        assert!(lines.iter().all(|line| line.spans[0].style.fg == tone.fg));
        let prose = span_of(&lines, "Mind").style;
        assert!(!prose.add_modifier.contains(Modifier::ITALIC));
    }
}

/// What GitHub shows as a plain quote is one here too, and an alert that is still being
/// written has its name already.
#[test]
fn only_a_mark_alone_on_its_line_makes_an_alert() {
    assert_eq!(
        text(&render("> [!NOTE] Title\n> Body", 80)),
        ["│ [!NOTE] Title Body"]
    );
    assert_eq!(text(&render("> [!info]\n> Body", 80)), ["│ [!info] Body"]);
    assert_eq!(text(&render("> [!NOTE]\n", 80)), ["│ Note"]);
}
