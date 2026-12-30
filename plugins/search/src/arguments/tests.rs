use super::*;

fn read(line: &[&str]) -> Result<Query, String> {
    let argv: Vec<String> = line.iter().map(|&word| word.to_owned()).collect();
    Query::read(&argv)
}

#[test]
fn the_words_are_joined_and_every_option_is_read() {
    let query = read(&["axum  graceful", "\tshutdown\n"]).expect("a query");
    assert_eq!(query.words, "axum graceful shutdown");
    assert_eq!((query.limit, query.since, query.json), (5, None, false));

    let line = [
        "--limit",
        "3",
        "--site=Docs.RS",
        "--site",
        "tokio.rs",
        "--since",
        "week",
        "--json",
        "select",
        "--",
        "--biased",
        "-",
    ];
    let query = read(&line).expect("a query");
    assert_eq!(query.words, "select --biased -");
    assert_eq!(query.sites, ["docs.rs", "tokio.rs"]);
    assert_eq!(
        (query.limit, query.since, query.json),
        (3, Some(Since::Week), true)
    );
    let bare = query.unfiltered();
    assert_eq!((bare.sites.len(), bare.since, bare.limit), (0, None, 3));
}

#[test]
fn what_cannot_be_read_says_why() {
    let long = "a".repeat(401);
    let many = vec!["--site=docs.rs"; 11];
    let many: Vec<&str> = many.into_iter().chain(["words"]).collect();
    let refused: &[(&[&str], &str)] = &[
        (&[], "there is no query"),
        (&["  ", "\u{200b}"], "there is no query"),
        (&[&long], "401 characters"),
        (&["--limit", "0", "a"], "from 1 to 10"),
        (&["--limit", "11", "a"], "from 1 to 10"),
        (&["a", "--limit"], "--limit needs a value"),
        (&["--since", "hour", "a"], "day, week, month, or year"),
        (&["--site", "https://docs.rs", "a"], "takes a host name"),
        (&["--exclude", "-a.com", "a"], "takes a host name"),
        (&["--site", "localhost", "a"], "takes a host name"),
        (&["--site", "a..com", "a"], "takes a host name"),
        (&["--site=a.com", "--exclude=b.com", "a"], "together"),
        (&many, "at most 10 hosts"),
        (&["--lang", "en"], "Put -- before"),
        (&["--json=yes", "a"], "unknown option"),
    ];
    for (line, why) in refused {
        let error = read(line).expect_err("refused");
        assert!(error.contains(why), "{line:?}: {error}");
    }
    assert!(read(&[&"a".repeat(400)]).is_ok());
}
