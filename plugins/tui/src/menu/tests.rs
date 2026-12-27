use super::*;

fn width(line: &Line<'_>) -> usize {
    line.spans.iter().map(Span::width).sum()
}

/// Every row of the box is the box's width, however little it has to say: a
/// row that is one cell over loses the right edge, and the list stops reading
/// as one box.
#[test]
fn every_row_is_the_boxes_own_width() {
    let palette = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
    for width_in in [80, 60, 43, 40, 20] {
        assert_eq!(
            width(&nothing(width_in, Source::Commands, false, &palette)),
            width_in
        );
        assert_eq!(
            width(&nothing(width_in, Source::Files, true, &palette)),
            width_in
        );
    }
    let rows = [
        Candidate {
            name: "resume".to_owned(),
            summary: "Resume a session from this directory".to_owned(),
            aliases: Vec::new(),
            ..Candidate::default()
        },
        Candidate {
            name: "a-command-whose-name-is-longer-than-the-terminal-it-is-listed-in".to_owned(),
            summary: "and whose summary does not fit either, which is the point".to_owned(),
            aliases: Vec::new(),
            ..Candidate::default()
        },
    ];
    for width_in in [80, 60, 40, 24] {
        for row in &rows {
            for selected in [false, true] {
                assert_eq!(
                    width(&line(width_in, row, "re", selected, &palette)),
                    width_in,
                    "a row of {width_in} cells"
                );
            }
        }
        assert_eq!(
            width(&list::edge('╭', '╮', width_in, palette.style(Role::Dim))),
            width_in
        );
    }
}

fn workspace() -> Files {
    let paths = [
        "README.md",
        "my notes/",
        "src/",
        "my notes/a b.txt",
        "src/main.rs",
        "src/menu.rs",
    ];
    let rows = paths.map(|path| servo_agent_sdk::Completion::new(path, ""));
    let mut files = Files::default();
    files.offer("", servo_agent_sdk::Completions::new(rows.to_vec()));
    files
}

fn command(name: &str) -> Candidate {
    Candidate {
        name: name.to_owned(),
        ..Candidate::default()
    }
}

fn skill(name: &str) -> Candidate {
    Candidate {
        name: name.to_owned(),
        kind: Kind::Skill,
        ..Candidate::default()
    }
}

/// A skill trigger is a `/` that begins a word, wherever the word is in the
/// line; what is typed is what is before the cursor, and it replaces the word.
#[test]
fn a_slash_trigger_is_a_slash_that_begins_a_word() {
    let said = |text: &str, cursor: usize| slash_at(text, cursor);
    assert_eq!(
        said("please /rev", 11),
        Some(Slash {
            range: 7..11,
            query: "rev".to_owned()
        })
    );
    assert_eq!(
        said("please /rev now", 11),
        Some(Slash {
            range: 7..11,
            query: "rev".to_owned()
        }),
        "the cursor in the middle: typed up to it, replaced to the end of the word"
    );
    assert_eq!(
        said("please /rev now", 10),
        Some(Slash {
            range: 7..11,
            query: "re".to_owned()
        })
    );
    assert_eq!(
        said("src/main.rs", 7),
        None,
        "a path inside a word is not one"
    );
    assert_eq!(said("https://example.com", 8), None, "nor is a URL");
    assert_eq!(said("please /rev now", 12), None, "past the word");
    assert_eq!(said("", 0), None);
}

/// A mention is an `@` that begins a word, wherever the word is in the line;
/// what is typed of it is what is before the cursor, and what it replaces is the
/// whole word.
#[test]
fn a_mention_is_an_at_that_begins_a_word() {
    let said = |text: &str, cursor: usize| mention_at(text, cursor);
    assert_eq!(
        said("look at @src/ma", 15),
        Some(Mention {
            range: 8..15,
            query: "src/ma".to_owned()
        })
    );
    assert_eq!(
        said("@", 1),
        Some(Mention {
            range: 0..1,
            query: String::new()
        })
    );
    assert_eq!(
        said("see @src/main.rs here", 8),
        Some(Mention {
            range: 4..16,
            query: "src".to_owned()
        }),
        "the cursor in the middle: typed up to it, replaced to the end of the word"
    );
    assert_eq!(
        said("one\n@sr", 7),
        Some(Mention {
            range: 4..7,
            query: "sr".to_owned()
        }),
        "on a later line"
    );
    assert_eq!(
        said("mail bob@example.com", 20),
        None,
        "an address is not one"
    );
    assert_eq!(
        said("look at @src/ma now", 19),
        None,
        "the cursor is past it"
    );
    assert_eq!(said("no mention", 5), None);
    assert_eq!(said("", 0), None);
}

/// A quote opened after the `@` holds whitespace in the path, until it closes.
#[test]
fn a_quoted_mention_holds_its_whitespace() {
    let text = r#"read @"my notes/a b"#;
    assert_eq!(
        mention_at(text, text.len()),
        Some(Mention {
            range: 5..text.len(),
            query: "my notes/a b".to_owned()
        })
    );
    let closed = r#"read @"my notes/a b.txt" and"#;
    assert_eq!(
        mention_at(closed, 20),
        Some(Mention {
            range: 5..24,
            query: "my notes/a b.".to_owned()
        }),
        "inside it, up to the closing quote"
    );
    assert_eq!(
        mention_at(closed, 24),
        None,
        "after the closing quote it is done"
    );
    assert_eq!(
        mention_at(r#"say "hi"@"x"#, 11),
        None,
        "a quote is not a mention unless it follows an `@` that begins a word"
    );
}

/// The list names a mention's files and the line it is in is not a command's.
#[test]
fn a_mention_opens_the_files_and_a_slash_opens_the_commands() {
    let files = workspace();
    let commands = [command("help"), command("model")];
    let text = "look at @src/ma";
    let menu = Menu::of(&commands, &files, text, text.len()).expect("a mention is open");
    assert_eq!(menu.source, Source::Files);
    assert_eq!(menu.range, 8..15);
    assert_eq!(menu.typed, "src/ma");
    assert_eq!(
        menu.rows
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        vec!["src/main.rs"]
    );

    let menu = Menu::of(&commands, &files, "/mo", 3).expect("a command is being named");
    assert_eq!(menu.source, Source::Commands);
    assert_eq!(menu.range, 0..3);

    // A command's line, a shell line and a line with nothing to name are not
    // offered a path, whatever the cursor is in.
    assert!(Menu::of(&commands, &files, "/model @sr", 10).is_none());
    assert!(Menu::of(&commands, &files, "!ls @sr", 7).is_none());
    assert!(Menu::of(&commands, &files, "plain words", 5).is_none());
    // A file spelled in full has nothing left to choose, and a path nothing
    // matches is a list that says so.
    assert!(Menu::of(&commands, &files, "@src/main.rs", 12).is_none());
    let none = Menu::of(&commands, &files, "@nothing", 8).expect("a mention is open");
    assert!(none.rows.is_empty());
}

/// A skill opens after a `/` that begins a later word, and only skills answer:
/// a command typed there would not run, while a skill can still be named.
#[test]
fn a_later_slash_opens_the_skills_and_replaces_only_its_word() {
    let files = workspace();
    let candidates = [command("help"), skill("review"), skill("revise")];
    let text = "please /rev";
    let menu = Menu::of(&candidates, &files, text, text.len()).expect("a skill is open");
    assert_eq!(menu.source, Source::Skills);
    assert_eq!(menu.range, 7..11);
    assert_eq!(menu.typed, "rev");
    assert_eq!(
        menu.rows
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        vec!["review", "revise"]
    );
    let mut menu = menu;
    menu.picked = 0;
    assert_eq!(
        menu.completed(text),
        Some(Completion {
            range: 7..11,
            text: "/review ".to_owned()
        })
    );

    let text = "please /rev now";
    let menu = Menu::of(&candidates, &files, text, 11).expect("open in the middle");
    assert_eq!(
        menu.completed(text),
        Some(Completion {
            range: 7..11,
            text: "/review".to_owned()
        }),
        "a space that is already there is not doubled"
    );
    assert!(
        Menu::of(&candidates, &files, "please /review", 14).is_none(),
        "a spelled skill has nothing left to choose"
    );
    assert!(
        Menu::of(&candidates, &files, "!ls /rev", 8).is_none(),
        "a shell line is not read for skills"
    );
    let none = Menu::of(&candidates, &files, "open /tmp/file", 13)
        .expect("a later slash opens the skill list");
    assert_eq!(none.source, Source::Skills);
    assert!(none.rows.is_empty(), "and says no skill matches");
    assert_eq!(
        Menu::of(&candidates, &files, "use /rev and @sr", 16).map(|menu| menu.source),
        Some(Source::Files),
        "an @ still answers under the cursor on a line that names a skill"
    );
}

/// A slash row's `/name` takes the accent and a file row's `@path` takes steer
/// blue; the typed part is bold in the same role.
#[test]
fn row_marks_take_the_prompt_roles() {
    let palette = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
    let accent = palette.style(Role::Accent);
    let slash = line(60, &skill("review"), "re", false, &palette);
    let left = &slash.spans[2..5];
    assert_eq!(left[0].content.as_ref(), "/");
    assert_eq!(left[0].style, accent);
    assert_eq!(left[1].content.as_ref(), "re");
    assert_eq!(left[1].style, accent.add_modifier(Modifier::BOLD));
    assert_eq!(left[2].content.as_ref(), "view");
    assert_eq!(left[2].style, accent);

    let steer = palette.style(Role::Steer);
    let file = Candidate {
        name: "src/main.rs".to_owned(),
        kind: Kind::File,
        ..Candidate::default()
    };
    let path = line(60, &file, "sr", false, &palette);
    let left = &path.spans[2..5];
    assert_eq!(left[0].content.as_ref(), "@");
    assert_eq!(left[0].style, steer);
    assert_eq!(left[1].content.as_ref(), "sr");
    assert_eq!(left[1].style, steer.add_modifier(Modifier::BOLD));
    assert_eq!(left[2].content.as_ref(), "c/main.rs");
    assert_eq!(left[2].style, steer);
}

/// Taking a row puts a path where the mention was, with the quoting and the
/// space the kind of row needs, and goes on into a directory.
#[test]
fn taking_a_row_writes_the_path_into_the_line() {
    let files = workspace();
    let take = |text: &str, rows_down: usize| {
        let mut menu = Menu::of(&[], &files, text, text.len()).expect("open");
        menu.picked = rows_down;
        menu.completed(text).expect("a row")
    };
    let done = take("read @sr", 0);
    assert_eq!(
        done,
        Completion {
            range: 5..8,
            text: "@src/".to_owned()
        },
        "a directory stays open: no space, and the list goes on inside it"
    );
    let done = take("read @src/mai", 0);
    assert_eq!(
        done.text, "@src/main.rs ",
        "a file is whole, and a space follows it"
    );
    let mut menu = Menu::of(&[], &files, "read @src/mai and", 13).expect("open in the middle");
    menu.picked = 0;
    assert_eq!(menu.range, 5..13);
    assert_eq!(
        menu.completed("read @src/mai and").map(|done| done.text),
        Some("@src/main.rs".to_owned()),
        "a space that is already there is not doubled"
    );
    let done = take("read @my", 0);
    assert_eq!(
        done.text, "@\"my notes/",
        "a quoted directory is left unclosed"
    );
    let done = take(r#"read @"my notes/a"#, 0);
    assert_eq!(
        done.text, "@\"my notes/a b.txt\" ",
        "a quoted file is closed"
    );

    let commands = [command("model")];
    let mut menu = Menu::of(&commands, &files, "/mo", 3).expect("open");
    menu.picked = 0;
    assert_eq!(
        menu.completed("/mo"),
        Some(Completion {
            range: 0..3,
            text: "/model ".to_owned()
        })
    );
}

/// The top edge says what the rows are, in the box's own width, and gives the
/// name up where it does not fit.
#[test]
fn the_top_edge_names_the_rows_and_stays_the_boxs_width() {
    let palette = Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false);
    let dim = palette.style(Role::Dim);
    for width_in in [80, 40, 27, 26, 12] {
        for source in [Source::Commands, Source::Skills, Source::Files] {
            let edge = list::titled_edge('╭', '╮', width_in, source.label(), dim);
            assert_eq!(width(&edge), width_in, "{source:?} at {width_in}");
        }
    }
    let edge: String = list::titled_edge('╭', '╮', 30, "Files", dim)
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(edge, format!("╭─ Files {}╮", "─".repeat(20)));
    let tight: String = list::titled_edge('╭', '╮', 8, "Files", dim)
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(tight, "╭──────╮", "no room for a name: the plain edge");
}

/// A quote that is never closed ends where the cursor is: what follows it on the
/// line is not part of the path, and taking a row must not take it away.
#[test]
fn an_unclosed_quote_ends_at_the_cursor() {
    let text = r#"look @"my di and more words, then send"#;
    let cursor = r#"look @"my di"#.len();
    assert_eq!(
        mention_at(text, cursor),
        Some(Mention {
            range: 5..cursor,
            query: "my di".to_owned()
        })
    );
    let two_lines = "look @\"my di\nand a second line";
    assert_eq!(
        mention_at(two_lines, "look @\"my di".len()).map(|mention| mention.range),
        Some(5..12)
    );
    let closed = r#"look @"my di" and more"#;
    assert_eq!(
        mention_at(closed, cursor).map(|mention| mention.range),
        Some(5..13),
        "a quote that does close it still ends it"
    );
}

fn offered(name: &str, values: &[&str]) -> Offered {
    Offered {
        name: name.to_owned(),
        rows: values
            .iter()
            .map(|value| Candidate {
                name: (*value).to_owned(),
                kind: Kind::Argument,
                ..Candidate::default()
            })
            .collect(),
    }
}

#[test]
fn a_commands_answer_is_listed_under_the_line_that_asked_and_taken_in_place_of_its_arguments() {
    let offered = offered("help", &["jobs list", "jobs logs"]);

    let menu = Menu::arguments(&offered, "/help jobs l").expect("a list");

    assert_eq!(menu.source, Source::Arguments);
    let done = menu.completed("/help jobs l").expect("a row");
    assert_eq!((done.range, done.text.as_str()), (0..12, "/help jobs list"));
}

#[test]
fn there_is_no_list_without_a_space_after_the_name_and_something_left_to_choose() {
    let offered = offered("help", &["jobs", "jobs logs"]);
    for line in [
        "/help",
        "/help jobs logs",
        "/other jobs l",
        "/help jobs\nmore",
        "help jobs l",
    ] {
        assert_eq!(Menu::arguments(&offered, line), None, "{line:?}");
    }
    assert_eq!(Menu::arguments(&Offered::default(), "/help j"), None);
    let whole = Menu::arguments(&offered, "/help jobs").expect("a longer one is left");
    assert_eq!((whole.rows.len(), whole.marked), (2, false));
    let all = Menu::arguments(&offered, "/help ").expect("a list");
    assert_eq!(all.rows.len(), 2, "all of it before anything is typed");
}

#[test]
fn a_line_past_its_commands_name_gives_the_name_and_what_follows() {
    assert_eq!(arguments_of("/resume  fix it"), Some(("resume", "fix it")));
    assert_eq!(arguments_of("/resume   "), Some(("resume", "")));
    for line in ["/resume", "resume fix", "/a b\nc"] {
        assert_eq!(arguments_of(line), None, "{line:?}");
    }
}
