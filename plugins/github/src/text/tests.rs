use super::*;

#[test]
fn a_title_is_one_line_that_draws_as_itself() {
    assert_eq!(title("Crash on startup"), "Crash on startup");
    assert_eq!(title("  Crash\r\n on\tstartup "), "Crash on startup");
    let hostile = title("a\u{1b}[31mred\u{202e}desrever");
    assert!(!hostile.contains(['\u{1b}', '\u{202e}']), "{hostile:?}");
    let whole = "é".repeat(TITLE_MAX);
    assert_eq!(title(&whole), whole);
    let cut = title(&"é".repeat(TITLE_MAX + 1));
    assert_eq!(cut.chars().count(), TITLE_MAX);
    assert!(cut.ends_with("é…"));
}

/// A cut body is no longer than the limit with its mark, and is cut between characters.
#[test]
fn a_body_is_cut_to_its_limit() {
    assert_eq!(body("It exits.\n"), Some("It exits.\n".to_owned()));
    assert_eq!(body(""), None);
    assert_eq!(body(" \n"), None);
    let whole = "x".repeat(BODY_MAX);
    assert_eq!(body(&whole), Some(whole));
    for long in ["x".repeat(BODY_MAX + 1), "é".repeat(BODY_MAX)] {
        let cut = body(&long).expect("something");
        assert!(
            cut.len() <= BODY_MAX && cut.len() > BODY_MAX - 4,
            "{}",
            cut.len()
        );
        assert!(cut.ends_with('…'));
    }
}

#[test]
fn an_address_is_of_a_page_and_plain() {
    let page = "https://github.com/acme/api/issues/123";
    assert_eq!(url(page), Some(page));
    assert_eq!(
        url("http://ghe.test/a/b/pull/1"),
        Some("http://ghe.test/a/b/pull/1")
    );
    let long = format!("https://github.com/{}", "a".repeat(URL_MAX));
    for other in [
        "",
        "https://",
        "https:///a",
        "javascript:alert(1)",
        "/acme/api",
        "https://github.com/a b",
        "https://github.com/\u{202e}",
        "https://github.com/\n",
        &long,
    ] {
        assert_eq!(url(other), None, "{other:?}");
    }
}
