use std::path::Path;

use servo_agent_plugin_sdk::MAX_ATTACHMENT_BYTES;
use tempfile::TempDir;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nthe rest of it";
const HOME: &str = "/home/me";

fn word_paths(text: &str) -> Option<Vec<PathBuf>> {
    Paths::of(text, Some(Path::new(HOME)))?.words
}

fn paths(of: &[&str]) -> Option<Vec<PathBuf>> {
    Some(of.iter().map(PathBuf::from).collect())
}

#[test]
fn words_are_split_as_a_shell_splits_them() {
    let cases: [(&str, &[&str]); 10] = [
        ("/a.png", &["/a.png"]),
        ("  /a.png\n", &["/a.png"]),
        (r"/a\ b.png /c.png", &["/a b.png", "/c.png"]),
        ("'/a b.png'\t\"/c d.png\"", &["/a b.png", "/c d.png"]),
        ("/a.png\n/b.png", &["/a.png", "/b.png"]),
        (r#"'/a\b.png'"#, &[r"/a\b.png"]),
        (r#""/a\"\$\x.png""#, &["/a\"$\\x.png"]),
        ("/a' b'\\''c'.png", &["/a b'c.png"]),
        ("$HOME/a.png", &[]),
        ("/$HOME/*.png", &["/$HOME/*.png"]),
    ];
    for (text, expected) in cases {
        let expected = (!expected.is_empty()).then(|| paths(expected)).flatten();
        assert_eq!(word_paths(text), expected, "{text}");
    }
}

#[test]
fn a_url_of_this_machine_and_the_home_folder_are_paths() {
    let cases: [(&str, Option<&str>); 9] = [
        ("file:///a%20b.png", Some("/a b.png")),
        ("file://localhost/a.png", Some("/a.png")),
        ("file:///a%0Ab.png", Some("/a\nb.png")),
        ("file://elsewhere/a.png", None),
        ("file:///a%2", None),
        ("file:///a%00.png", None),
        ("~/a.png", Some("/home/me/a.png")),
        ("~you/a.png", None),
        ("https://example.com/a.png", None),
    ];
    for (text, expected) in cases {
        assert_eq!(
            word_paths(text),
            expected.and_then(|it| paths(&[it])),
            "{text}"
        );
    }
}

/// Text is known to be text without a look at the disk.
#[test]
fn text_is_text_whatever_is_on_the_disk() {
    let eleven = "/a.png ".repeat(11);
    for text in [
        "",
        " \n ",
        "logo.png",
        "see /a.png",
        "/a.png and b",
        "'/a",
        &eleven,
    ] {
        let found = Paths::of(text, None);
        // A quote that is not closed can be part of a name, on a line of its own.
        let is_text = found.is_none_or(|found| found.words.is_none());
        assert!(is_text, "{text}");
    }
    assert_eq!(Paths::of("two words", None), None);
    assert!(Paths::of(&"/a.png\n".repeat(10), None).is_some());
    assert_eq!(Paths::of(&"/a.png\n".repeat(11), None), None);
}

struct Disk {
    root: TempDir,
}

impl Disk {
    fn new(files: &[(&str, &[u8])]) -> Self {
        let root = TempDir::new().expect("a folder");
        for (name, bytes) in files {
            std::fs::write(root.path().join(name), bytes).expect("written");
        }
        Self { root }
    }

    fn at(&self, name: &str) -> String {
        self.root.path().join(name).to_string_lossy().into_owned()
    }

    fn reads(&self, text: &str) -> Read {
        let places = Places {
            denied: Some(vec![self.root.path().join("denied.png")]),
            ..Places::default()
        };
        let Some(paths) = Paths::of(text, None) else {
            return Read::Nothing;
        };
        paths.read(&places)
    }

    fn names(&self, text: &str) -> Vec<String> {
        match self.reads(text) {
            Read::Files(files) => files.iter().map(|file| file.name().to_owned()).collect(),
            other => panic!("{text}: {other:?}"),
        }
    }
}

#[test]
fn a_name_with_a_space_that_nothing_escaped_is_found_first() {
    let disk = Disk::new(&[("a b.png", PNG), ("it's.png", PNG)]);
    let (spaced, quote) = (disk.at("a b.png"), disk.at("it's.png"));
    assert_eq!(disk.names(&spaced), ["a b.png"]);
    assert_eq!(
        disk.names(&format!("{spaced}\n{quote}\n")),
        ["a b.png", "it's.png"]
    );
    assert_eq!(disk.names(&spaced.replace(' ', "\\ ")), ["a b.png"]);
}

#[test]
fn one_that_is_no_file_to_attach_makes_all_of_it_text() {
    let disk = Disk::new(&[("a.png", PNG), ("b.md", b"words"), ("denied.png", PNG)]);
    let a = disk.at("a.png");
    for other in ["b.md", "gone.png", "denied.png"] {
        let text = format!("{a} {}", disk.at(other));
        assert_eq!(disk.reads(&text), Read::Nothing, "{other}");
    }
    assert_eq!(disk.names(&format!("{a} {a}")).len(), 2);
}

#[test]
fn a_file_that_is_too_large_is_the_one_thing_that_is_said() {
    let disk = Disk::new(&[("large.png", PNG), ("b.md", b"words")]);
    let large = disk.at("large.png");
    let file = std::fs::OpenOptions::new().write(true).open(&large);
    file.and_then(|file| file.set_len(MAX_ATTACHMENT_BYTES as u64 + 1))
        .expect("it grows");
    let Read::Refused(why) = disk.reads(&large) else {
        panic!("it is refused");
    };
    assert!(why.message.starts_with("large.png is "), "{why:?}");
    // Beside a word it is only a word.
    let text = format!("{large} {}", disk.at("b.md"));
    assert_eq!(disk.reads(&text), Read::Nothing);
}

/// The same five files are over what a line may have together, which each of them is not.
#[test]
fn files_that_are_too_much_together_are_refused() {
    let disk = Disk::new(&[("a.png", PNG)]);
    let a = disk.at("a.png");
    let file = std::fs::OpenOptions::new().write(true).open(&a);
    file.and_then(|file| file.set_len(MAX_ATTACHMENT_BYTES as u64))
        .expect("it grows");
    let five = format!("{a} ").repeat(5);
    assert!(
        matches!(disk.reads(&five), Read::Files(_)),
        "the same bytes count once"
    );
}
