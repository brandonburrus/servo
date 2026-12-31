use super::*;

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|word| (*word).to_owned()).collect()
}

#[test]
fn a_file_is_read_from_a_byte_or_a_line() {
    let read = |argv: &[&str]| asked(&words(argv)).map(|(file, from)| (file.to_owned(), from));
    let file = || "outputs/a.txt".to_owned();
    assert_eq!(read(&["outputs/a.txt"]), Ok((file(), From::Byte(0))));
    assert_eq!(
        read(&["outputs/a.txt", "--from", "7"]),
        Ok((file(), From::Byte(7)))
    );
    assert_eq!(
        read(&["--line", "3", "outputs/a.txt"]),
        Ok((file(), From::Line(3)))
    );
    for wrong in [
        &[][..],
        &["--from"],
        &["a", "b"],
        &["a", "--from", "-1"],
        &["a", "--line", "x"],
        &["a", "--from", "1", "--line", "1"],
    ] {
        assert!(read(wrong).is_err(), "{wrong:?}");
    }
    let text = "one\ntwo\nthree".as_bytes();
    assert_eq!(start_of("a", text, 1), Ok(0));
    assert_eq!(start_of("a", text, 3), Ok(8));
    assert!(start_of("a", text, 0).is_err());
    assert!(start_of("a", text, 4).is_err());
    assert!(start_of("a", "one\n".as_bytes(), 2).is_err());
}

#[test]
fn a_long_file_says_how_to_go_on() {
    let whole = "a line\n".repeat(4_000);
    let mut from = 0;
    let mut joined = String::new();
    while from < whole.len() {
        let shown = part("f", whole.as_bytes(), from).expect("a part");
        let Some((text, rest)) = shown.split_once("[bytes ") else {
            joined.push_str(&shown);
            break;
        };
        joined.push_str(text);
        let next = rest.split("--from ").nth(1).expect("a way on");
        from = next.trim_end_matches("]\n").parse().expect("a number");
    }
    assert_eq!(joined, whole);

    // One character must not be cut in two.
    let wide = "é".repeat(PART);
    let shown = part("f", wide.as_bytes(), 0).expect("a part");
    assert!(!shown.contains('\u{fffd}'));

    assert_eq!(part("f", b"", 0), Ok(String::new()));
    assert!(part("f", b"ab", 2).is_err());
    assert!(part("f", b"a\0b", 0).is_err());
}

#[test]
fn only_files_of_a_skill_and_saved_output_are_found() {
    let folder = tempfile::tempdir().expect("a folder");
    let at = |path: &str| folder.path().join(path);
    for made in ["skills/returns", "session/outputs"] {
        std::fs::create_dir_all(at(made)).expect("made");
    }
    for file in [
        "skills/returns/a.md",
        "session/outputs/b.txt",
        "session/events.jsonl",
        "c",
    ] {
        std::fs::write(at(file), "text").expect("written");
    }
    std::os::unix::fs::symlink(at("c"), at("skills/link")).expect("a link");
    let read = Read::new(vec![at("skills")]);
    let find = |file: &str| read.find(file, Some(&at("session")));
    let whole = |path: &str| at(path).display().to_string();
    assert!(find(&whole("skills/returns/a.md")).is_ok());
    assert!(find("outputs/b.txt").is_ok());
    for closed in [
        "events.jsonl".to_owned(),
        "outputs/../events.jsonl".to_owned(),
        "outputs".to_owned(),
        whole("c"),
        whole("skills/link"),
        whole("skills/returns/../../c"),
        "/etc/passwd".to_owned(),
        "missing".to_owned(),
    ] {
        assert_eq!(
            find(&closed),
            Err(format!(
                "{closed} is no file of a skill and no saved output"
            ))
        );
    }
}
