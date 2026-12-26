use std::path::Path;

use super::*;

fn check(file: &Path, lines: &[(u64, &str)]) -> Check {
    Check {
        comment: 1,
        file: file.to_owned(),
        lines: lines
            .iter()
            .map(|(number, text)| (*number, (*text).to_owned()))
            .collect(),
    }
}

#[test]
fn lines_are_found_where_they_were_or_at_the_only_other_place() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a");
    let found_in = |text: &str, lines: &[(u64, &str)]| {
        std::fs::write(&file, text).unwrap();
        found(&check(&file, lines))
    };
    let two = [(2, "b"), (3, "    c")];
    assert_eq!(found_in("a\nb\n\tc\n", &two), Found::By(0));
    assert_eq!(found_in("a\r\nb\r\n    c\r\n", &two), Found::By(0));
    assert_eq!(found_in("b\n    c", &two), Found::By(-1));
    assert_eq!(found_in("0\na\nb\n    c\n", &two), Found::By(1));
    assert_eq!(found_in("a\nb\n\n    c\n", &two), Found::Changed);
    assert_eq!(found_in("", &two), Found::Changed);
    // With two places it is not known which one is meant.
    assert_eq!(found_in("}\nx\n}\n", &[(2, "}")]), Found::Changed);
    // Lines with others between them.
    assert_eq!(
        found_in("0\na\nx\nb\n", &[(1, "a"), (3, "b")]),
        Found::By(1)
    );
}

#[test]
fn what_is_no_file_has_no_lines() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("gone");
    assert_eq!(found(&check(&gone, &[(1, "a")])), Found::Changed);
    assert_eq!(found(&check(dir.path(), &[(1, "a")])), Found::Changed);
    #[cfg(unix)]
    {
        // A diff has where a link leads.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("/dev/zero", &link).unwrap();
        assert_eq!(found(&check(&link, &[(1, "/dev/zero")])), Found::By(0));
    }
}
