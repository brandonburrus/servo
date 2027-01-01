use super::*;

fn around(words: &str, text: &str) -> Option<String> {
    Words::parse(words).expect("a word").around(text)
}

fn matches(words: &str, text: &str) -> bool {
    around(words, text).is_some()
}

#[test]
fn every_word_has_to_be_there_in_any_order_and_any_case() {
    let text = "Swap the Token Buckets for a window";
    assert!(matches("bucket token", text));
    assert!(matches("WINDOW", text));
    assert!(!matches("token refill", text));
}

#[test]
fn quotes_keep_words_together_and_can_be_looked_for() {
    assert!(matches("\"token bucket\"", "a token bucket"));
    assert!(!matches("\"token bucket\"", "a bucket and a token"));
    // Whatever space is between them.
    assert!(matches("\"token\n  bucket\"", "a token bucket"));
    // One that is not closed goes on to the end.
    assert!(!matches("\"bucket token", "a token bucket"));
    assert!(matches(r#"say \"hi\""#, r#"he may say "hi" now"#));
    assert!(!matches(r#"\"hi\""#, "hi"));
    assert!(matches(r"a\b", r"in a\b here"));
}

#[test]
fn no_word_is_nothing_to_look_for() {
    for nothing in ["", "  ", "\"\"", "\" \" \""] {
        assert!(Words::parse(nothing).is_none(), "{nothing:?}");
    }
}

#[test]
fn case_is_ignored_in_every_language() {
    for (words, text) in [
        ("straße", "STRASSE"),
        ("STRASSE", "Straße"),
        ("ΟΔΟΣ", "οδος"),
        ("οδός", "ΟΔΌΣ"),
        ("привет", "ПРИВЕТ"),
        ("kelvin", "\u{212a}elvin"),
        ("office", "o\u{fb03}ce"),
        ("ı", "ı"),
    ] {
        assert!(matches(words, text), "{words} in {text}");
    }
    assert!(!matches("i", "ı"));
}

/// The list decides which lines are read although their bytes do not match, so one that is
/// missing from it would be a session that is not found.
#[test]
fn the_characters_that_are_like_plain_letters_are_all_known() {
    let like: Vec<char> = ('\u{80}'..=char::MAX)
        .filter(|char| folded(*char).any(|fold| fold.is_ascii()))
        .collect();
    let mut known = LIKE_ASCII.to_vec();
    known.sort_unstable();
    assert_eq!(like, known);
}

#[test]
fn the_bytes_of_a_line_never_rule_out_what_its_text_holds() {
    for (words, text) in [
        ("token bucket", "the Token\nBucket"),
        ("\"token bucket\"", "token\n\tbucket"),
        (r#"\"quoted\" c:\dir"#, "a \"Quoted\" path C:\\Dir"),
        ("kelvin", "\u{212a}elvin"),
        ("strasse", "Straße"),
        ("straße", "STRASSE"),
        ("token", "to\u{1b}[1mken"),
        ("token", "to\u{202e}ken"),
        (r"ends\", r"it ends\ here"),
        (r#"a\""#, "a\" b"),
    ] {
        let words = Words::parse(words).expect("a word");
        let line = serde_json::to_vec(text).expect("a line");
        assert!(words.can_be_in(&line), "{words:?} in {text:?}");
        let clean = servo_agent_plugin_sdk::display_safe(text);
        let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.around(&clean).is_some(), "{words:?} in {clean:?}");
    }
    let words = Words::parse("token bucket").expect("a word");
    assert!(!words.can_be_in(b"\"a token\""));
    assert!(!words.can_be_in("\"a token, größer\"".replace('ß', "s").as_bytes()));
}

#[test]
fn a_long_text_is_cut_around_the_match() {
    let long = format!("{}the needle {}", "before ".repeat(50), "after ".repeat(50));
    let shown = around("needle", &long).expect("a match");
    assert!(shown.starts_with("…before "), "{shown}");
    assert!(shown.contains("the needle after"), "{shown}");
    assert!(shown.ends_with('…'), "{shown}");
    assert!(shown.chars().count() <= AROUND + 2, "{shown}");

    let first = around("needle", &format!("needle {}", "x ".repeat(200))).expect("a match");
    assert!(first.starts_with("needle x"), "{first}");
    let last = around("needle", &format!("{}needle", "x ".repeat(200))).expect("a match");
    assert!(last.ends_with("x needle"), "{last}");
    // One word that is longer than all that is shown.
    let one = around("needle", &format!("{}needle", "x".repeat(500))).expect("a match");
    assert!(one.starts_with('…') && one.ends_with("needle"), "{one}");
}

/// A letter that becomes two when case is ignored moves everything after it.
#[test]
fn the_cut_is_at_the_match_and_not_beside_it() {
    let text = format!("{} needle {}", "ß".repeat(300), "y ".repeat(200));
    let shown = around("needle", &text).expect("a match");
    assert!(shown.contains("needle y"), "{shown}");
}

#[test]
fn of_several_parts_the_one_that_holds_a_word_is_shown() {
    let words = Words::parse("suite slow").expect("a word");
    let parts = ["cargo test", "Run the slow suite"];
    let shown = words.around_any(&parts);
    assert_eq!(shown.as_deref(), Some("Run the slow suite"));
    let words = Words::parse("cargo slow").expect("a word");
    assert_eq!(words.around_any(&parts).as_deref(), Some("cargo test"));
}
