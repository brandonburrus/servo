use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn address(path: &str) -> Address {
    Address::read(&format!("https://a.com/{path}")).expect("an address")
}

fn page(path: &str, text: &str) -> Page {
    Page {
        from: address(path),
        title: Some("T".to_owned()),
        text: text.to_owned(),
        through: Some("Tavily".to_owned()),
    }
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_000_000 + seconds)
}

#[test]
fn a_page_is_kept_for_fifteen_minutes_under_both_of_its_addresses() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("pages"));
    assert_eq!(store.find(&address("a"), at(0)), None);
    let page = page("moved", "text");
    let file = store.keep(&address("a"), &page, at(0)).expect("kept");
    assert_eq!(file, home.path().join("pages/1.md"));
    let mode = |path: &Path| fs::metadata(path).expect("a file").permissions().mode() & 0o777;
    assert_eq!(
        (mode(&file), mode(&home.path().join("pages"))),
        (0o600, 0o700)
    );

    let kept = Kept {
        page,
        file,
        at: at(0),
    };
    assert_eq!(store.find(&address("a"), at(899)), Some(kept.clone()));
    // Another process that opens the session finds it too.
    let again = Store::new(home.path().join("pages"));
    assert_eq!(again.find(&address("moved"), at(1)), Some(kept));
    assert_eq!(store.find(&address("a"), at(900)), None);
    assert_eq!(store.find(&address("b"), at(1)), None);
    assert_eq!(store.find(&address("a"), UNIX_EPOCH), None);
}

#[test]
fn a_page_that_is_read_again_replaces_the_one_before() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().to_owned());
    store
        .keep(&address("a"), &page("a", "old"), at(0))
        .expect("kept");
    let file = store
        .keep(&address("a"), &page("a", "new"), at(1))
        .expect("kept");
    assert!(file.ends_with("2.md"));
    let kept = store.find(&address("a"), at(2)).expect("a page");
    assert_eq!(kept.page.text, "new");
    fs::remove_file(file).expect("gone");
    assert_eq!(store.find(&address("a"), at(2)), None);
}

#[test]
fn the_oldest_pages_make_way() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().to_owned());
    for number in 1..=PAGES + 2 {
        let name = number.to_string();
        store
            .keep(&address(&name), &page(&name, "x"), at(0))
            .expect("kept");
    }
    assert_eq!(store.find(&address("2"), at(1)), None);
    assert!(store.find(&address("3"), at(1)).is_some());
    let files = fs::read_dir(home.path()).expect("the folder").count();
    assert_eq!(files, PAGES + 1);
}

#[test]
fn an_index_that_cannot_be_read_starts_again_and_numbers_past_the_files() {
    let home = tempfile::tempdir().expect("a folder");
    fs::write(home.path().join(INDEX), "{").expect("written");
    fs::write(home.path().join("1.md"), "one").expect("written");
    fs::write(home.path().join("7.md"), "seven").expect("written");
    let store = Store::new(home.path().to_owned());
    assert_eq!(store.find(&address("a"), at(0)), None);
    let file = store
        .keep(&address("a"), &page("a", "x"), at(0))
        .expect("kept");
    assert_eq!(file, home.path().join("8.md"));
    let text = |name: &str| fs::read_to_string(home.path().join(name)).expect("a page");
    assert_eq!((text("1.md"), text("7.md")), ("one".into(), "seven".into()));
    let next = store.keep(&address("b"), &page("b", "y"), at(0));
    assert_eq!(next.expect("kept"), home.path().join("9.md"));
}

#[test]
fn pages_that_are_kept_at_once_have_a_file_each() {
    let home = tempfile::tempdir().expect("a folder");
    let keep = |number: usize| {
        let store = Store::new(home.path().to_owned());
        let text = number.to_string();
        let file = store.keep(&address(&text), &page(&text, &text), at(0));
        assert_eq!(
            fs::read_to_string(file.expect("kept")).expect("the page"),
            text
        );
    };
    std::thread::scope(|scope| {
        for number in 0..16 {
            scope.spawn(move || keep(number));
        }
    });
}
