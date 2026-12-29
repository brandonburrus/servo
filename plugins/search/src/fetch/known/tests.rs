use super::*;

fn has(known: &Known, address: &str) -> bool {
    known.has(&Address::read(address).expect("an address"))
}

#[test]
fn an_address_that_the_owner_typed_is_known_however_it_is_written() {
    for text in [
        "Read https://docs.rs/tokio please",
        "What does docs.rs/tokio say?",
        "See (https://docs.rs/tokio).",
        "[the docs](https://docs.rs/tokio), and more",
        "`http://docs.rs/tokio#select`",
        "<https://docs.rs/tokio>",
        "is it\nhttps://DOCS.rs/tokio?",
    ] {
        let known = Known::default();
        known.typed(text, None);
        assert!(has(&known, "https://docs.rs/tokio"), "{text}");
    }
    let known = Known::default();
    known.typed("https://en.wikipedia.org/wiki/Rust_(language)", None);
    assert!(has(&known, "https://en.wikipedia.org/wiki/Rust_(language)"));
}

#[test]
fn only_the_whole_address_is_known() {
    let known = Known::default();
    known.typed("https://a.com/setup and me@b.com and file:///c.com", None);
    for other in [
        "https://a.com/",
        "https://a.com/setup?v=secret",
        "https://a.com/setup/",
        "https://a.com:8443/setup",
        "https://www.a.com/setup",
        "https://b.com/",
        "https://c.com/",
    ] {
        assert!(!has(&known, other), "{other}");
    }
}

#[test]
fn what_a_search_found_is_known() {
    let known = Known::default();
    known.found(
        ["https://a.com/x#y", "not an address", "http://localhost/"],
        None,
    );
    assert!(has(&known, "https://a.com/x"));
    assert_eq!(known.0.read().expect("the addresses").addresses.len(), 1);
}

#[test]
fn there_is_an_end_to_what_is_remembered() {
    let known = Known::default();
    let many: Vec<String> = (0..=MOST).map(|n| format!("https://a.com/{n}")).collect();
    known.found(many.iter().map(String::as_str), None);
    assert_eq!(known.0.read().expect("the addresses").addresses.len(), MOST);
}

#[test]
fn a_resumed_session_knows_them_again() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().join("search");
    Known::default().typed("a.com/x and a.com/x", Some(&folder));
    let resumed = Known::default();
    resumed.found(["https://b.com/"], Some(&folder));
    assert!(has(&resumed, "https://a.com/x") && has(&resumed, "https://b.com/"));
    let kept = fs::read_to_string(folder.join(FILE)).expect("the file");
    assert_eq!(kept, "https://a.com/x\nhttps://b.com/\n");
}
