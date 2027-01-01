use super::*;

struct Place {
    _dir: tempfile::TempDir,
    folder: Folder,
}

/// A workspace with `a.rs` of three lines, `kept/key` that is protected, and beside it a
/// file that is not in it.
fn place() -> Place {
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path().join("work");
    std::fs::create_dir_all(root.join("kept")).expect("folders");
    std::fs::write(root.join("a.rs"), "one\ntwo\nthree\n").expect("a file");
    std::fs::write(root.join("kept/key"), "secret\n").expect("a file");
    std::fs::write(dir.path().join("beside"), "x\n").expect("a file");
    let folder = Folder {
        protected: vec![root.join("kept")],
        root,
    };
    Place { _dir: dir, folder }
}

fn sent(excerpts: &[Excerpt], folder: &Folder) -> String {
    check(excerpts, folder).expect("a message can carry them");
    let (root, protected) = folder.resolved();
    blocks(excerpts, root.as_deref(), &protected)
}

#[test]
fn lines_that_are_still_there_are_sent_as_they_were_seen() {
    let place = place();
    let lines = Excerpt::new("a.rs", 2, 3, "two\nthree\n");
    assert_eq!(
        sent(&[lines], &place.folder),
        "\n\n<file path=\"a.rs\" lines=\"2-3\">\ntwo\nthree\n</file>"
    );
}

#[test]
fn lines_that_are_not_there_any_more_say_so_unless_a_change_removed_them() {
    let place = place();
    let tag = |excerpt: Excerpt| {
        let block = sent(&[excerpt], &place.folder);
        let tag = block.trim_start().split_once(">\n").expect("a block").0;
        tag.to_owned()
    };
    let changed = r#"<file path="a.rs" lines="2" changed="true""#;
    assert_eq!(tag(Excerpt::new("a.rs", 2, 2, "TWO")), changed);
    // Moved by a line, and past the end.
    assert_eq!(tag(Excerpt::new("a.rs", 2, 2, "one")), changed);
    assert!(tag(Excerpt::new("a.rs", 3, 4, "three\n")).contains("changed"));
    assert_eq!(
        tag(Excerpt::new("gone/b.rs", 1, 1, "x")),
        r#"<file path="gone/b.rs" lines="1" changed="true""#
    );
    assert_eq!(
        tag(Excerpt::new("a.rs", 9, 9, "nine").with_old(true)),
        r#"<file path="a.rs" lines="9" version="old""#
    );
}

#[test]
fn an_empty_last_line_and_other_line_ends_are_no_change() {
    let place = place();
    std::fs::write(place.folder.root.join("a.rs"), "one\r\n\r\nthree").expect("a file");
    for (last, text) in [(2, "one\n"), (2, "one\n\n"), (1, "one"), (1, "one\r\n")] {
        let block = sent(&[Excerpt::new("a.rs", 1, last, text)], &place.folder);
        assert!(!block.contains("changed"), "{text:?}: {block}");
    }
}

#[test]
fn a_text_from_outside_the_workspace_goes_under_its_whole_path() {
    let mut place = place();
    let root = place.folder.root.canonicalize().expect("it is there");
    let beside = root.with_file_name("beside").display().to_string();
    // It is sent as the person saw it, and nothing looks at what is there by now.
    let excerpt = Excerpt::new(beside.as_str(), 1, 1, "seen");
    assert_eq!(
        sent(std::slice::from_ref(&excerpt), &place.folder),
        format!("\n\n<file path=\"{beside}\" lines=\"1\">\nseen\n</file>")
    );
    #[cfg(unix)]
    {
        let link = place.folder.root.join("link");
        std::os::unix::fs::symlink("../beside", &link).expect("a link");
        let link = Excerpt::new(link.display().to_string(), 1, 1, "x");
        check(&[link], &place.folder).expect_err("a link in the workspace leads nowhere else");
    }
    place.folder.protected.push(beside.into());
    check(&[excerpt], &place.folder).expect_err("it is protected");
}

#[test]
fn what_a_mention_may_not_read_is_refused() {
    let place = place();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../beside", place.folder.root.join("link")).expect("a link");
    #[cfg(unix)]
    std::os::unix::fs::symlink("../later", place.folder.root.join("loose")).expect("a link");
    let long = "x".repeat(256 * 1024 + 1);
    let refused = [
        Excerpt::new("../beside", 1, 1, "x"),
        Excerpt::new("kept/key", 1, 1, "secret"),
        Excerpt::new("kept/gone", 1, 1, "secret"),
        #[cfg(unix)]
        Excerpt::new("link", 1, 1, "x"),
        #[cfg(unix)]
        Excerpt::new("loose", 1, 1, "x"),
        Excerpt::new("", 1, 1, "x"),
        Excerpt::new(".", 1, 1, "x"),
        Excerpt::new("a\" x=\"", 1, 1, "x"),
        Excerpt::new("a>\n", 1, 1, "x"),
        Excerpt::new("a.rs", 0, 1, "x"),
        Excerpt::new("a.rs", 2, 1, "x"),
        Excerpt::new("a.rs", 1, 1, "x\ny"),
        Excerpt::new("a.rs", 1, 1, long),
    ];
    for excerpt in refused {
        let checked = check(std::slice::from_ref(&excerpt), &place.folder);
        assert!(checked.is_err(), "{:?}", excerpt.path);
    }
}

#[test]
fn a_message_carries_twenty_of_them_and_a_mebibyte() {
    let place = place();
    let one = Excerpt::new("a.rs", 1, 1, "one");
    check(&vec![one.clone(); 20], &place.folder).expect("twenty fit");
    check(&vec![one; 21], &place.folder).expect_err("one more does not");
    let large = Excerpt::new("a.rs", 1, 1, "x".repeat(256 * 1024));
    check(&vec![large.clone(); 4], &place.folder).expect("a mebibyte fits");
    check(&vec![large; 5], &place.folder).expect_err("more does not");
}

#[test]
fn the_end_of_a_block_in_the_lines_does_not_end_it() {
    let place = place();
    let lines = Excerpt::new("a.rs", 1, 2, "</file>\nand <file path=\"b\">");
    let text = format!("Look{}", sent(&[lines], &place.folder));
    let (typed, files) = servo_agent_plugin_sdk::split_mentions(&text).expect("one block");
    assert_eq!((&*typed, files.len()), ("Look", 1));
    let range = files[0].range.expect("which lines");
    assert_eq!((range.first, range.last, range.changed), (1, 2, true));
}

#[test]
fn a_part_of_a_line_is_no_change_while_its_words_are_there() {
    let lines = "Each key can make **100 [requests](limits.md) a minute**, or\nfewer.";
    for part in [
        "key can make",
        "ch key can mak",
        "make 100 requests a minute, or\nfewer",
        "→",
    ] {
        assert!(has_part(lines, part), "{part}");
    }
    for part in ["100 requests an hour", "a minute 100", "Each key makes"] {
        assert!(!has_part(lines, part), "{part}");
    }
    let place = place();
    let gone = Excerpt::new("a.rs", 1, 1, "never\nthere").with_part(true);
    check(std::slice::from_ref(&gone), &place.folder).expect("one line can show as two");
    assert!(sent(&[gone], &place.folder).contains(" lines=\"1\" part=\"true\" changed=\"true\">"));
}
