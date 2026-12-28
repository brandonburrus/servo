use super::*;

/// The looks of `text` as `words: look` lines, which is what a reader sees of them.
fn seen(text: &str) -> Vec<(String, String)> {
    seen_with(text, &[])
}

fn seen_with(text: &str, own: &[Range<usize>]) -> Vec<(String, String)> {
    let look = |look: &Look| {
        let tone = look.tone.map(|tone| format!("{tone:?}").to_lowercase());
        let modifier = (!look.modifier.is_empty()).then(|| {
            format!("{:?}", look.modifier)
                .to_lowercase()
                .replace(" | ", " ")
        });
        let words: Vec<String> = tone.into_iter().chain(modifier).collect();
        words.join(" ")
    };
    looks(text, own)
        .iter()
        .map(|(range, it)| (text[range.clone()].to_owned(), look(it)))
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |(text, look): &(&str, &str)| ((*text).to_owned(), (*look).to_owned());
    list.iter().map(owned).collect()
}

#[test]
fn plain_words_and_marks_that_are_not_closed_yet_are_plain() {
    for text in [
        "",
        "Fix the cart",
        "Make this **bold and `this code",
        "#1 is not a heading, nor is #",
        "a * b * c and snake_case_name",
        "~/a and ~/b, or ~/a,~/b",
        "2 < 3 && 4 > 3",
        "Read\n---",
        "A list:\n-",
    ] {
        let words = seen(text).into_iter().filter(|(_, look)| look != "dim");
        assert_eq!(words.collect::<Vec<_>>(), [], "{text}");
    }
}

#[test]
fn emphasis_keeps_its_marks_and_dims_them() {
    assert_eq!(
        seen("a **b** *c* ~~d~~ `e`"),
        pairs(&[
            ("**", "dim bold"),
            ("b", "bold"),
            ("**", "dim bold"),
            ("*", "dim italic"),
            ("c", "italic"),
            ("*", "dim italic"),
            ("~~", "dim crossed_out"),
            ("d", "crossed_out"),
            ("~~", "dim crossed_out"),
            ("`", "dim"),
            ("e", "accent"),
            ("`", "dim"),
        ])
    );
    assert_eq!(
        seen("**a `b`**"),
        pairs(&[
            ("**", "dim bold"),
            ("a ", "bold"),
            ("`", "dim bold"),
            ("b", "accent bold"),
            ("`**", "dim bold"),
        ])
    );
}

#[test]
fn a_heading_takes_the_look_its_level_has_in_a_reply() {
    assert_eq!(
        seen("# One\n## Two\n### Three\ntext"),
        pairs(&[
            ("# ", "dim"),
            ("One", "steer bold underlined"),
            ("## ", "dim"),
            ("Two", "heading bold"),
            ("### ", "dim"),
            ("Three", "steer bold"),
        ])
    );
}

#[test]
fn lists_quotes_rules_and_links_step_back_behind_their_words() {
    assert_eq!(
        seen("- a\n- [x] b\n- [ ] c\n\n12. d"),
        pairs(&[
            ("-", "dim"),
            ("-", "dim"),
            ("[x]", "accent"),
            ("-", "dim"),
            ("[ ]", "dim"),
            ("12.", "dim"),
        ])
    );
    assert_eq!(
        seen("> a\n> > b\n\n---"),
        pairs(&[
            ("> ", "dim italic"),
            ("a\n", "italic"),
            ("> > ", "dim italic"),
            ("b\n", "italic"),
            ("---", "dim"),
        ])
    );
    assert_eq!(
        seen("See [the ticket](https://a.example/4) and <https://b.example>"),
        pairs(&[
            ("[", "dim"),
            ("the ticket", "underlined"),
            ("](https://a.example/4)", "dim"),
            ("<", "dim"),
            ("https://b.example", "underlined"),
            (">", "dim"),
        ])
    );
}

#[test]
fn code_in_a_fence_has_its_syntax_and_an_open_fence_goes_on() {
    let closed = seen("```rust\nlet a = \"é\";\n```\n**b**");
    assert_eq!(closed[0], ("```rust".into(), "dim".into()));
    let code = |text: &str| {
        let found = closed.iter().find(|(words, _)| words == text);
        found.map(|(_, look)| look.as_str())
    };
    assert!(code("let").is_some_and(|look| look.starts_with("code(")));
    assert!(code("b").is_some_and(|look| look == "bold"), "{closed:?}");
    let fences = closed.iter().filter(|(words, _)| words.contains("```"));
    assert_eq!(fences.count(), 2, "{closed:?}");

    let open = seen("```\n**b**\n# c\n``");
    let code = &open[1..];
    assert!(
        code.iter().all(|(_, look)| look == "code(normal)"),
        "{open:?}"
    );
    assert_eq!(code.len(), 3, "all of it is code: {open:?}");
}

#[test]
fn a_mark_in_a_mention_or_a_paste_is_a_part_of_it() {
    let text = "@__init__.py and **b**";
    let own = std::slice::from_ref(&(0..12));
    let words: Vec<_> = seen_with(text, own).into_iter().map(|it| it.0).collect();
    assert_eq!(words, ["**", "b", "**"]);
}

#[test]
fn a_mark_gives_the_color_and_the_markdown_the_weight() {
    let chrome = Chrome {
        dim: Style::new().add_modifier(Modifier::DIM),
        ..Chrome::default()
    };
    let text = "**a @b c**";
    let mention = Style::new().fg(ratatui::style::Color::Blue);
    let written = looks(text, std::slice::from_ref(&(4..6)));
    let drawn = beneath(&[(4..6, mention)], &written, &chrome);
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let mark = bold.add_modifier(Modifier::DIM);
    assert_eq!(
        drawn,
        [
            (0..2, mark),
            (2..4, bold),
            (4..6, mention.add_modifier(Modifier::BOLD)),
            (6..8, bold),
            (8..10, mark),
        ]
    );
}

#[test]
fn a_text_nobody_typed_is_not_read() {
    let long = "**a** ".repeat(LONGEST / 5);
    assert!(looks(&long, &[]).is_empty());
}

#[test]
fn the_same_text_is_read_once() {
    let mut written = Written::default();
    let first = written.of("**a**", Vec::new());
    assert!(Arc::ptr_eq(&first, &written.of("**a**", Vec::new())));
    assert_eq!(written.of("a", Vec::new()).len(), 0);
}
