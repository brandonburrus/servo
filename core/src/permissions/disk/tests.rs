use super::*;

#[test]
fn a_part_of_a_pattern_matches_the_names_bash_would() {
    for (pattern, name, matches) in [
        ("*", "anything", true),
        ("*.sql", "1.sql", true),
        ("*.sql", "1.sqlite", false),
        ("a*b*c", "a--b--b--c", true),
        ("a*b*c", "a--b--b", false),
        ("?.sql", "1.sql", true),
        ("?.sql", "12.sql", false),
        ("[12].sql", "2.sql", true),
        ("[1-3]x", "2x", true),
        ("[!1-3]x", "2x", false),
        ("[^1]x", "2x", true),
        ("[]a]", "]", true),
        ("[a-]", "-", true),
        ("[[:digit:]]*", "9z", true),
        ("[\\]]*", "]z", true),
        ("\\*?", "*a", true),
        ("\\*?", "ba", false),
        ("[ab*", "[abc", true),
    ] {
        let shape = Shape::of(pattern).expect("a wildcard");
        assert_eq!(shape.matches(name), matches, "{pattern}: {name}");
    }
    for plain in ["a", "\\*", "[a", "a]", ""] {
        assert!(Shape::of(plain).is_none(), "{plain}");
    }
}

#[test]
fn a_pattern_goes_down_through_folders() {
    let temp = tempfile::tempdir().expect("a directory");
    let root = temp.path();
    std::fs::create_dir_all(root.join("a/b")).expect("folders");
    for file in ["a/1", "a/b/1", "a/b/2", ".hidden"] {
        std::fs::write(root.join(file), "").expect("a file");
    }
    let found = |pattern: &str| {
        let mut found: Vec<String> = Disk::new()
            .matches(pattern, root)
            .found
            .iter()
            .map(|path| {
                path.strip_prefix(root)
                    .unwrap_or(path)
                    .display()
                    .to_string()
            })
            .collect();
        found.sort();
        found.dedup();
        found
    };
    assert_eq!(found("*/1"), ["a/1"]);
    assert_eq!(found("**/1"), ["a/1", "a/b/1"]);
    assert_eq!(found("*hidden"), [".hidden"]);
    assert_eq!(found("a/x*"), ["a/x*"]);
    assert_eq!(found("a/\\*"), ["a/*"]);
    assert_eq!(found("/nowhere/*"), ["/nowhere/*"]);
}

#[test]
fn looking_stops_when_there_is_too_much() {
    let temp = tempfile::tempdir().expect("a directory");
    for name in ["1", "2", "3"] {
        std::fs::write(temp.path().join(name), "").expect("a file");
    }
    let disk = Disk::new();
    assert_eq!(disk.holds(temp.path(), &|_| false), Found::No);
    assert_eq!(
        disk.holds(temp.path(), &|path| path.ends_with("3")),
        Found::Yes
    );
    assert_eq!(disk.holds(&temp.path().join("4"), &|_| true), Found::No);
    disk.left.set(2);
    assert_eq!(disk.holds(temp.path(), &|_| false), Found::Unsure);
    assert_eq!(disk.names(temp.path()), None);
    let matches = disk.matches("*", temp.path());
    assert_eq!(matches.found, Vec::<PathBuf>::new());
    assert_eq!(matches.unread, [temp.path()]);
}
