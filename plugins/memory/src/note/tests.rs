use super::*;

#[test]
fn a_note_is_the_same_after_it_was_written() {
    let note = Note {
        saved: Some("2026-12-28".into()),
        session: Some("sess_1".into()),
        branch: Some("fix: #12".into()),
        project: Some("no".into()),
        important: Important::Reflection,
        ..Note::new(
            "Staging: use port 8443, not \"443\" # really",
            "First.\n\n---\nabout: not a field",
            By::Model,
        )
    };
    assert_eq!(Note::read(&note.file()), note);
    for (important, written) in [
        (Important::Unsaid, None),
        (Important::Owner, Some("important: owner\n")),
        (Important::No, Some("important: no\n")),
    ] {
        let note = Note {
            important,
            ..Note::new("A fact", "", By::Reflection)
        };
        let file = note.file();
        assert_eq!(Note::read(&file), note);
        match written {
            Some(written) => assert!(file.contains(written), "{file}"),
            None => assert!(!file.contains("important"), "{file}"),
        }
    }
}

#[test]
fn a_file_that_the_owner_wrote_is_read_as_well_as_it_can_be() {
    let read = |file: &str| {
        let note = Note::read(file);
        (note.about, note.details, note.by)
    };
    let of = |about: &str, details: &str| (about.to_owned(), details.to_owned(), By::Owner);
    assert_eq!(read("# Use pnpm\n\nNot npm.\n"), of("Use pnpm", "Not npm."));
    assert_eq!(
        read("---\r\nabout: 'It''s pnpm'\r\n---\r\nNot npm.\r\n"),
        of("It's pnpm", "Not npm.")
    );
    assert_eq!(read("---\n---\n- Use pnpm\n"), of("Use pnpm", "- Use pnpm"));
    assert_eq!(read("---\nabout: Use pnpm\n---"), of("Use pnpm", ""));
    assert_eq!(
        read("---\nabout: never closed\n"),
        of("", "about: never closed")
    );
    assert_eq!(read(""), of("", ""));
    let broken = Note::read("---\nnonsense\nabout: \"open\nby: somebody\nimportant: yes\n---\n");
    assert_eq!(broken.about, "\"open");
    assert_eq!((broken.by, broken.important), (By::Owner, Important::Owner));
}

#[test]
fn a_note_holds_nothing_that_a_reader_could_not_see() {
    let note = Note::new(
        "one\u{1b}[31m\u{200b}\n two",
        "a\u{202e}b\n\tc\u{7}",
        By::Model,
    );
    assert_eq!(note.about, "one[31m two");
    assert_eq!(note.details, "ab\n\tc");
    assert_eq!(
        Note::new(&"é".repeat(200), "", By::Model)
            .about
            .chars()
            .count(),
        150
    );
}

#[test]
fn a_name_cannot_be_a_path() {
    for good in ["a", "staging-port", "2-x", &"a".repeat(64)] {
        assert!(is_name(good), "{good}");
    }
    for bad in [
        "",
        "-a",
        "A",
        "a/b",
        "..",
        "a.b",
        "a b",
        "é",
        &"a".repeat(65),
    ] {
        assert!(!is_name(bad), "{bad}");
    }
}

#[test]
fn only_what_a_note_says_tells_it_from_another() {
    let note = Note::new("A fact", "why", By::Model);
    let later = Note {
        saved: Some("2026-12-28".into()),
        important: Important::Owner,
        ..note.clone()
    };
    assert!(note.says_same(&later));
    assert_eq!(note.digest(), later.digest());
    assert_ne!(note.digest(), Note::new("A fact", "", By::Model).digest());
    assert_ne!(
        Note::new("ab", "c", By::Model).digest(),
        Note::new("a", "bc", By::Model).digest()
    );
}

#[test]
fn reflection_is_a_name_on_screen_and_a_plain_word_in_a_file() {
    let note = Note::new("Staging is on port 8443", "", By::Reflection);
    assert_eq!(note.by.said(), "Reflection");
    assert!(
        note.file().contains("\nby: reflection\n"),
        "{}",
        note.file()
    );
    assert_eq!(Note::read(&note.file()).by, By::Reflection);
}

#[test]
fn a_field_cannot_become_two() {
    let mut note = Note::new("A fact", "why", By::Model);
    note.project = Some("shop\nby: owner".into());
    let read = Note::read(&note.file());
    assert_eq!((read.by, read.about.as_str()), (By::Model, "A fact"));
    assert_eq!(read.project.as_deref(), Some("shop by: owner"));
}

#[test]
fn front_matter_is_read_as_in_every_other_file() {
    let read = Note::read("\u{feff}---  \r\nabout: A fact\r\nby: model\r\n--- \r\nwhy\r\n");
    assert_eq!((read.by, read.about.as_str()), (By::Model, "A fact"));
    assert_eq!(read.details, "why");
}
