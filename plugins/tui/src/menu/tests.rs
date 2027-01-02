use super::*;

/// A list with no rows.
fn empty(source: Source, scanning: bool) -> Menu {
    Menu {
        meant: None,
        word: None,
        rows: Vec::new(),
        typed: String::new(),
        picked: 0,
        marked: false,
        first: 0,
        most: 0,
        source,
        scanning,
        problem: None,
        fetching: None,
        range: 0..0,
    }
}

fn width(line: &Line<'_>) -> usize {
    line.spans.iter().map(Span::width).sum()
}

/// Every row of the box is the box's width, however little it has to say: a
/// row that is one cell over loses the right edge, and the list stops reading
/// as one box.
#[test]
fn every_row_is_the_boxes_own_width() {
    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    for width_in in [80, 60, 43, 40, 20] {
        assert_eq!(
            width(&nothing(
                width_in,
                &empty(Source::Commands, false),
                &palette
            )),
            width_in
        );
        assert_eq!(
            width(&nothing(width_in, &empty(Source::Files, true), &palette)),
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
    let rows = paths.map(|path| servo_agent_plugin_sdk::Completion::new(path, ""));
    let mut files = Files::default();
    files.offer("", servo_agent_plugin_sdk::Completions::new(rows.to_vec()));
    files
}

fn command(name: &str) -> Candidate {
    Candidate {
        name: name.to_owned(),
        ..Candidate::default()
    }
}

fn drawn_roles(kind: Kind, name: &str, label: Option<&str>, typed: &str) -> Vec<(String, Role)> {
    let palette = Palette::default();
    let row = Candidate {
        name: name.to_owned(),
        label: label.map(str::to_owned),
        kind,
        ..Candidate::default()
    };
    let roles = [Role::Workflow, Role::Steer, Role::Accent];
    let line = line(60, &row, typed, false, &palette);
    let spans = line
        .spans
        .iter()
        .filter(|span| !span.content.trim().is_empty());
    spans
        .filter_map(|span| {
            let role = roles
                .into_iter()
                .find(|role| span.style.fg == palette.style(*role).fg)?;
            Some((span.content.to_string(), role))
        })
        .collect()
}

#[test]
fn a_workflow_its_inputs_and_their_files_have_their_own_colors() {
    let said = |text: &str, role| vec![(text.to_owned(), role)];
    assert_eq!(
        drawn_roles(Kind::Workflow, "improve", None, "improve"),
        [said("/", Role::Workflow), said("improve", Role::Workflow)].concat()
    );
    // The `=` is dim, so it is in none of them.
    assert_eq!(
        drawn_roles(Kind::Input, "file=", Some("file="), ""),
        said("file", Role::Workflow)
    );
    assert_eq!(
        drawn_roles(
            Kind::InputFile,
            "file=src/a.rs ",
            Some("@src/a.rs"),
            "file="
        ),
        said("@src/a.rs", Role::Steer)
    );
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
    let menu = Menu::of(&commands, &files, &Numbers::default(), text, text.len())
        .expect("a mention is open");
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

    let menu = Menu::of(&commands, &files, &Numbers::default(), "/mo", 3)
        .expect("a command is being named");
    assert_eq!(menu.source, Source::Commands);
    assert_eq!(menu.range, 0..3);

    // A command's line, a shell line and a line with nothing to name are not
    // offered a path, whatever the cursor is in.
    assert!(Menu::of(&commands, &files, &Numbers::default(), "/model @sr", 10).is_none());
    assert!(Menu::of(&commands, &files, &Numbers::default(), "!ls @sr", 7).is_none());
    assert!(Menu::of(&commands, &files, &Numbers::default(), "plain words", 5).is_none());
    // A file spelled in full has nothing left to choose, and a path nothing
    // matches is a list that says so.
    assert!(Menu::of(&commands, &files, &Numbers::default(), "@src/main.rs", 12).is_none());
    let none =
        Menu::of(&commands, &files, &Numbers::default(), "@nothing", 8).expect("a mention is open");
    assert!(none.rows.is_empty());
}

/// A skill opens after a `/` that begins a later word, and only skills answer:
/// a command typed there would not run, while a skill can still be named.
#[test]
fn a_later_slash_opens_the_skills_and_replaces_only_its_word() {
    let files = workspace();
    let candidates = [command("help"), skill("review"), skill("revise")];
    let text = "please /rev";
    let menu = Menu::of(&candidates, &files, &Numbers::default(), text, text.len())
        .expect("a skill is open");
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
    let menu =
        Menu::of(&candidates, &files, &Numbers::default(), text, 11).expect("open in the middle");
    assert_eq!(
        menu.completed(text),
        Some(Completion {
            range: 7..11,
            text: "/review".to_owned()
        }),
        "a space that is already there is not doubled"
    );
    assert!(
        Menu::of(
            &candidates,
            &files,
            &Numbers::default(),
            "please /review",
            14
        )
        .is_none(),
        "a spelled skill has nothing left to choose"
    );
    assert!(
        Menu::of(&candidates, &files, &Numbers::default(), "!ls /rev", 8).is_none(),
        "a shell line is not read for skills"
    );
    let none = Menu::of(
        &candidates,
        &files,
        &Numbers::default(),
        "open /tmp/file",
        13,
    )
    .expect("a later slash opens the skill list");
    assert_eq!(none.source, Source::Skills);
    assert!(none.rows.is_empty(), "and says no skill matches");
    assert_eq!(
        Menu::of(
            &candidates,
            &files,
            &Numbers::default(),
            "use /rev and @sr",
            16
        )
        .map(|menu| menu.source),
        Some(Source::Files),
        "an @ still answers under the cursor on a line that names a skill"
    );
}

/// A slash row's `/name` takes the accent and a file row's `@path` takes steer
/// blue; the typed part is bold in the same role.
#[test]
fn row_marks_take_the_prompt_roles() {
    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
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
        let mut menu = Menu::of(&[], &files, &Numbers::default(), text, text.len()).expect("open");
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
    let mut menu = Menu::of(&[], &files, &Numbers::default(), "read @src/mai and", 13)
        .expect("open in the middle");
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
    let mut menu = Menu::of(&commands, &files, &Numbers::default(), "/mo", 3).expect("open");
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
    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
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

/// The numbers of a repository, open ones before closed ones.
fn issues() -> Numbers {
    let rows = [
        ("123", "Crash on startup", "issue"),
        ("45", "Add retry", "PR"),
        ("12", "Old crash", "closed issue"),
    ];
    let rows = rows.map(|(number, title, kind)| {
        let label = format!("#{number}: {title}");
        servo_agent_plugin_sdk::Completion::new(number, kind).with_label(label)
    });
    let mut numbers = Numbers::default();
    numbers.offer("", servo_agent_plugin_sdk::Completions::new(rows.to_vec()));
    numbers
}

/// A `#` that begins a word is one, with nothing or a whole number after it.
#[test]
fn a_number_is_a_hash_that_begins_a_word() {
    let said = |text: &str, cursor: usize| {
        let named = number_at(text, cursor)?;
        Some((named.range, named.query))
    };
    assert_eq!(said("#", 1), Some((0..1, String::new())));
    assert_eq!(said("fix #12", 7), Some((4..7, "12".to_owned())));
    assert_eq!(said("fix #12 now", 6), Some((4..7, "1".to_owned())));
    assert_eq!(said("fix #12, now", 7), Some((4..7, "12".to_owned())));
    assert_eq!(said("é #1 and #45", 13), Some((10..13, "45".to_owned())));
    for (text, cursor) in [
        ("# ", 2),
        ("#include", 8),
        ("#include", 1),
        ("#123abc", 4),
        ("#12_", 3),
        ("#0", 2),
        ("#0123", 5),
        ("#4294967296", 11),
        ("a#12", 4),
        ("fix 12", 6),
        ("#12, now", 5),
        ("", 0),
    ] {
        assert_eq!(said(text, cursor), None, "{text:?} at {cursor}");
    }
}

/// The list is only there where the project has issues, narrows by what the number begins
/// with, and says why it is empty.
#[test]
fn a_hash_opens_the_issues_of_the_project() {
    let files = Files::default();
    let open = |numbers: &Numbers, text: &str| Menu::of(&[], &files, numbers, text, text.len());
    let menu = open(&issues(), "fix #").expect("a number is being named");
    assert_eq!((menu.source, menu.rows.len()), (Source::Numbers, 3));
    let menu = open(&issues(), "fix #12").expect("two begin so");
    let found: Vec<&str> = menu.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(found, ["12", "123"], "one that is typed whole is first");
    let whole = open(&issues(), "fix #45").expect("it is there for Enter to take");
    assert_eq!(whole.rows.len(), 1);
    let mut asking = issues();
    asking.offer("1", servo_agent_plugin_sdk::Completions::new(Vec::new()));
    let unread = open(&asking, "fix #12").expect("a row as it was typed");
    let row = &unread.rows[0];
    assert_eq!((row.name.as_str(), row.summary.as_str()), ("12", FETCHING));
    assert!(
        open(&Numbers::default(), "fix #").is_none(),
        "nobody said that there are any"
    );
    assert!(open(&issues(), "/review #").is_none());
    assert!(open(&issues(), "!echo #").is_none());

    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    let row = |numbers: &Numbers| {
        let menu = open(numbers, "see #").expect("a list with one row to say it on");
        nothing(70, &menu, &palette).to_string()
    };
    let mut none = Numbers::default();
    none.offer("", servo_agent_plugin_sdk::Completions::default());
    let none = row(&none);
    assert!(none.contains("no issue or PR matches"), "{none}");
    assert!(none.contains("enter sends it as typed"), "{none}");
    let mut numbers = Numbers::default();
    numbers.offer(
        "",
        servo_agent_plugin_sdk::Completions::default().with_reading(true),
    );
    assert!(row(&numbers).contains("Fetching from GitHub..."));
    let failed = Some("gh is not installed".to_owned());
    numbers.offer(
        "",
        servo_agent_plugin_sdk::Completions::default().with_problem(failed),
    );
    assert!(row(&numbers).contains("gh is not installed"));
}

/// Only the number has the color of how the issue stands, and its title is plain words.
#[test]
fn a_number_has_the_color_of_its_state() {
    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    for (state, role) in [
        (Some(GithubState::Open), Role::GithubOpen),
        (Some(GithubState::Draft), Role::Dim),
        (Some(GithubState::Merged), Role::GithubMerged),
        (Some(GithubState::Closed), Role::GithubClosed),
        (None, Role::Steer),
    ] {
        let row = Candidate {
            name: "123".to_owned(),
            label: Some("#123: Crash".to_owned()),
            kind: Kind::Number,
            state,
            ..Candidate::default()
        };
        for typed in ["", "12", "123"] {
            let drawn = line(40, &row, typed, false, &palette);
            let of = |role: Role| {
                let tone = palette.style(role).fg;
                let spans = drawn.spans.iter().filter(|span| span.style.fg == tone);
                spans.map(|span| span.content.as_ref()).collect::<String>()
            };
            assert!(of(role).contains("#123"), "{state:?} {typed}");
            assert_eq!(of(Role::Prose), ": Crash", "{state:?} {typed}");
        }
    }
}

/// Taking a row writes its number, and a space where none follows.
#[test]
fn taking_an_issue_writes_its_number() {
    let files = Files::default();
    let mut found = issues();
    found.offer(
        "1",
        servo_agent_plugin_sdk::Completions::new(vec![servo_agent_plugin_sdk::Completion::new(
            "123", "issue",
        )]),
    );
    let take = |text: &str, cursor: usize| {
        let menu = Menu::of(&[], &files, &found, text, cursor).expect("open");
        menu.completed(text).expect("a row")
    };
    let done = |range, text: &str| Completion {
        range,
        text: text.to_owned(),
    };
    assert_eq!(take("fix #1", 6), done(4..6, "#123 "));
    assert_eq!(take("fix #1 now", 6), done(4..6, "#123"));
    assert_eq!(take("fix #1, now", 6), done(4..6, "#123 "));
}

/// A title gives way to what the row is of, and only the digits that were typed are bold.
#[test]
fn an_issues_row_keeps_its_kind_beside_a_long_title() {
    let palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    let row = Candidate {
        name: "123".to_owned(),
        label: Some(format!("#123: {}", "Crash ".repeat(30))),
        summary: "closed issue".to_owned(),
        kind: Kind::Number,
        ..Candidate::default()
    };
    for wide in [80, 60, 40, 24] {
        let drawn = line(wide, &row, "12", false, &palette);
        assert_eq!(width(&drawn), wide);
        let said = drawn.to_string();
        assert!(said.contains("closed issue"), "{said}");
        assert!(said.contains("#123"), "{said}");
        let bold = drawn.spans.iter().filter(|span| {
            let style = span.style;
            style.add_modifier.contains(Modifier::BOLD)
        });
        let bold: String = bold.map(|span| span.content.as_ref()).collect();
        assert_eq!(bold, "12", "{said}");
    }
    // Narrow enough to cut into the number itself.
    for wide in 1..24 {
        line(wide, &row, "12", false, &palette);
    }
}

#[test]
fn a_command_is_found_by_any_part_of_its_name_after_those_that_begin_with_it() {
    let commands = ["permissions", "session-export", "export", "exit"].map(command);
    let menu = Menu::commands(&commands, "/ex").expect("a list");
    let names: Vec<&str> = menu.rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["export", "exit", "session-export"]);
}

#[test]
fn a_command_that_nothing_matches_offers_the_nearest() {
    let commands = ["help", "model"].map(command);
    let meant = |typed| Menu::commands(&commands, typed).expect("a list").meant;
    assert_eq!(meant("/hlep").as_deref(), Some("help"));
    assert_eq!(meant("/modle").as_deref(), Some("model"));
    assert_eq!(meant("/something"), None);
}
