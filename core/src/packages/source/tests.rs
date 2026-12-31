use super::*;

fn parse(written: &str) -> Result<Source, PackageError> {
    Source::parse(written, Path::new("/work"), Some(Path::new("/home/me")))
}

fn repository(written: &str) -> (String, Ref) {
    match parse(written).unwrap_or_else(|error| panic!("{written}: {error}")) {
        Source::Repository { address, at } => (address.to_string(), at),
        Source::Folder(folder) => panic!("{written} is the folder {}", folder.display()),
    }
}

#[test]
fn each_way_to_name_a_repository_is_read() {
    let github = "https://github.com/obra/superpowers";
    let sha = "a".repeat(40);
    let named = |name: &str| Ref::Named(name.to_owned());
    for (written, address, at) in [
        ("obra/superpowers", github, Ref::Default),
        ("obra/superpowers.git", github, Ref::Default),
        ("obra/superpowers@v5.0", github, named("v5.0")),
        ("obra/superpowers@fix/a@b", github, named("fix/a@b")),
        // Only the repository can say whether it has one of that name.
        ("obra/superpowers@20250101", github, named("20250101")),
        ("obra/superpowers@deadbeef", github, named("deadbeef")),
        (
            &format!("obra/superpowers@{sha}"),
            github,
            Ref::Commit(sha.clone()),
        ),
        (
            "https://git.example.com:8443/a/b.git/",
            "https://git.example.com:8443/a/b.git",
            Ref::Default,
        ),
        (
            "https://git.example.com/a/b@main",
            "https://git.example.com/a/b",
            named("main"),
        ),
    ] {
        assert_eq!(repository(written), (address.to_owned(), at), "{written}");
    }
    assert!(
        matches!(repository(&format!("a/b@{}", "B".repeat(64))).1, Ref::Commit(sha) if sha == "b".repeat(64))
    );
}

#[test]
fn a_folder_is_written_as_one() {
    for (written, folder) in [
        ("./a", "/work/./a"),
        ("../a", "/work/../a"),
        (".", "/work/."),
        ("/a/b@c", "/a/b@c"),
        ("~/a", "/home/me/a"),
        ("~", "/home/me/"),
    ] {
        assert_eq!(
            parse(written).unwrap(),
            Source::Folder(folder.into()),
            "{written}"
        );
    }
    assert!(Source::parse("~/a", Path::new("/"), None).is_err());
}

#[test]
fn what_could_do_harm_is_refused() {
    for written in [
        "",
        "name",
        "a/b/c",
        "-a/b",
        "a/--upload-pack=x",
        "http://example.com/a",
        "ssh://git@example.com/a",
        "git@github.com:a/b",
        "file:///etc",
        "ext::sh -c x",
        "https://token@github.com/a/b",
        "https://u:p@github.com/a/b",
        "https://github.com",
        "https://github.com/a/b?x=1",
        "https://github.com/a/b#x",
        "a/b@",
        "a/b@-x",
        "a/b@a..b",
        "a/b@a b",
        "a/b@x.lock",
        "a/b@refs/../x",
        "a/b@x:y",
        "a/b@x@{1}",
    ] {
        assert!(parse(written).is_err(), "{written}");
    }
    let error = parse("https://u:hunter2@github.com/a/b").unwrap_err();
    assert!(error.problem().contains("login"), "{error}");
}

#[test]
fn the_last_part_of_an_address_is_its_name() {
    assert_eq!(Address::github("a/b.git").unwrap().last(), "b");
    assert_eq!(Address::parse("https://x.org/a/c.git").unwrap().last(), "c");
}
