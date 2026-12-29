use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use servo_agent_sdk::palette::{Palette, Theme};

use super::*;

fn draft(text: &str) -> Draft {
    Draft {
        text: text.to_owned(),
        ..Draft::default()
    }
}

fn page<'a>(draft: &'a Draft, folder: Option<&'a Path>) -> Page<'a> {
    Page {
        draft,
        cursor: 0,
        commands: &[],
        agents: &[],
        folder,
        added: None,
        own: &[],
        looks: &[],
        spelling: true,
    }
}

fn dictionary() -> &'static Words {
    static WORDS: OnceLock<Words> = OnceLock::new();
    WORDS.get_or_init(|| Words::read(None, None).expect("the dictionary that is built in"))
}

fn misspelled(text: &str) -> Vec<String> {
    let draft = draft(text);
    let looks = crate::written::looks(text, &[]);
    let page = Page {
        looks: &looks,
        ..page(&draft, None)
    };
    let found = dictionary().misspelled(page).into_iter();
    found.map(|at| text[at].to_owned()).collect()
}

#[test]
fn only_words_that_are_misspelled_are_found() {
    assert_eq!(
        misspelled("Please seperate the tax, so that I recieve totals. Definately do!"),
        ["seperate", "recieve", "Definately"]
    );
    assert_eq!(misspelled("(\"teh\", well-definde)"), ["teh", "definde"]);
}

#[test]
fn words_of_code_and_names_are_left_alone() {
    for text in [
        "Rebase the worktree and dedupe the async middleware's config in stdout",
        "Round it in to_cents, src/crat.rs, crat.rs, cratTotal, CRTA and v2x",
        "Ask Ghostty and Brandonn about it, or https://exmaple.com/adress",
        "Use `teh` here:\n\n```\nrecieve teh\n```\n",
        "It's Servo's, and I don’t mind if they're the parser’s",
        "The feture-flag-nmae stays",
    ] {
        assert_eq!(misspelled(text), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn a_message_in_another_language_has_no_marks() {
    let text = "bitte trenne die steuer von der summe damit alles richtig gerundet wird";
    assert_eq!(misspelled(text), Vec::<String>::new());
}

/// Every word of the list is needed, and spelled as a word that is looked for.
#[test]
fn the_words_of_code_can_be_found() {
    for word in CODE.split_whitespace() {
        assert_eq!(
            word,
            bare(word).to_lowercase(),
            "{word} would never be found"
        );
    }
}

#[test]
fn a_misspelled_word_waits_until_it_is_left() {
    let proof = Proof::default();
    let _ = proof.words.set(Words::read(None, None).expect("it reads"));
    let draft = draft("so I recieve");
    let at = |cursor| {
        let page = page(&draft, None);
        proof.read(Page { cursor, ..page }).to_vec()
    };
    assert_eq!(at(12), [], "it is being typed");
    assert_eq!(at(2), [(5..12, Doubt::Misspelled)]);
    let typed = proof.misspelled(Page {
        cursor: 12,
        ..page(&draft, None)
    });
    assert_eq!(typed, std::slice::from_ref(&(5..12)), "the key finds it");
    assert_eq!(proof.suggest("recieve")[0], "receive");
    assert!(proof.suggest("teh").len() <= OFFERED);
}

#[test]
fn the_dictionary_comes_on_its_own() {
    let mut proof = Proof::default();
    let draft = draft("I recieve it");
    assert!(proof.read(page(&draft, None)).is_empty());
    let until = Instant::now() + Duration::from_secs(20);
    while !proof.came() {
        assert!(Instant::now() < until, "it never came");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!proof.came(), "it comes once");
    assert_eq!(proof.read(page(&draft, None)).len(), 1);
}

#[test]
fn a_file_that_is_not_there_is_unknown() {
    let dir = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(dir.path().join("src")).expect("a folder in it");
    std::fs::write(dir.path().join("src/cart.rs"), "").expect("a file");
    let text = "see @src/cart.rs, @src/cart.sr, @src @docs:guide @ada and me@src/no";
    let draft = draft(text);
    let agents = ["ada".to_owned()];
    let proof = Proof::default();
    let page = Page {
        agents: &agents,
        spelling: false,
        ..page(&draft, Some(dir.path()))
    };
    let found = proof.read(page);
    let found: Vec<_> = found
        .iter()
        .map(|(at, is)| (&text[at.clone()], *is))
        .collect();
    assert_eq!(found, [("@src/cart.sr,", Doubt::Unknown)]);
    let typing = Page {
        cursor: text.find(", @src @").expect("the name's end"),
        ..page
    };
    assert!(proof.read(typing).is_empty(), "it is being typed");
}

#[test]
fn a_command_that_is_not_there_is_unknown() {
    let review = Candidate {
        name: "review".to_owned(),
        aliases: vec!["check".to_owned()],
        ..Candidate::default()
    };
    let proof = Proof::default();
    for (text, unknown) in [
        ("/revew the change", true),
        ("/review the change", false),
        ("/Check the change", false),
        ("/tmp/log is full", false),
        ("/ is a mark", false),
    ] {
        let draft = draft(text);
        let page = Page {
            commands: std::slice::from_ref(&review),
            cursor: text.len(),
            ..page(&draft, None)
        };
        assert_eq!(!proof.read(page).is_empty(), unknown, "{text}");
    }
}

#[test]
fn a_word_that_was_added_is_kept_for_every_session() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("home/words.txt");
    own::keep(Some(&path), "cartly").expect("it writes");
    std::fs::write(&path, "cartly\nTaxly").expect("a person writes too");
    own::keep(Some(&path), "roundly").expect("it writes");
    let text = std::fs::read_to_string(&path).expect("it is there");
    assert_eq!(text, "cartly\nTaxly\nroundly\n");
    let words = Words::read(None, Some(&path)).expect("the dictionary");
    assert!(words.has("Cartly") && words.has("taxly") && !words.has("cartli"));
}

#[test]
fn names_in_the_project_are_words() {
    let dir = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(dir.path().join("plugins/frobnitz_kit")).expect("folders");
    std::fs::create_dir_all(dir.path().join("target/blurgh")).expect("folders");
    let words = Words::read(Some(dir.path()), None).expect("the dictionary");
    assert!(words.has("frobnitz"));
    assert!(!words.has("blurgh"), "it was built");
}

#[test]
fn a_line_goes_under_what_has_a_look_already() {
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let drawn = under(vec![(2..6, bold)], &[(4..9, Doubt::Misspelled)]);
    assert_eq!(
        drawn,
        [
            (2..4, bold),
            (4..6, curl::tagged(bold, Doubt::Misspelled)),
            (6..9, curl::tagged(Style::new(), Doubt::Misspelled)),
        ]
    );
}

#[test]
fn a_line_is_curly_only_where_the_terminal_has_one() {
    let drawn = |curls| {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 3, 1));
        buffer.set_string(0, 0, "a", curl::tagged(Style::new(), Doubt::Unknown));
        buffer.set_string(1, 0, "b", curl::tagged(Style::new(), Doubt::Misspelled));
        buffer.set_string(2, 0, "c", Style::new());
        curl(
            &mut buffer,
            &Palette::new(Theme::dark(), true, false),
            curls,
        );
        buffer
    };
    let curly = drawn(Curls(true));
    let is_curly = |x: u16| {
        let symbol = curly[(x, 0)].symbol();
        symbol.starts_with("\u{1b}[4:3m\u{1b}[58:2::") && symbol.ends_with("\u{1b}[4:0m\u{1b}[59m")
    };
    assert!(is_curly(0) && is_curly(1));
    assert_ne!(
        curly[(0, 0)].symbol().replace('a', "b"),
        curly[(1, 0)].symbol(),
        "each has its color"
    );
    assert_eq!(curly[(2, 0)].symbol(), "c");
    let straight = drawn(Curls(false));
    assert_eq!(straight[(1, 0)].symbol(), "b");
    for (x, lined) in [(0, true), (1, true), (2, false)] {
        let cell = &straight[(x, 0)];
        assert_eq!(cell.modifier.contains(Modifier::UNDERLINED), lined);
        assert_eq!(cell.underline_color, ratatui::style::Color::Reset);
    }
}
