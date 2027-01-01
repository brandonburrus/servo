use std::path::{Path, PathBuf};

use regex::RegexBuilder;
use servo_agent_plugin_sdk::{PathGlob, PathPlaces};

use super::*;

/// The expression inside a filter, put back together and read as the profile
/// reader would.
fn read(filter: &str) -> String {
    let mut text = String::new();
    let mut quoted = false;
    let mut characters = filter.chars();
    while let Some(character) = characters.next() {
        match character {
            '"' => quoted = !quoted,
            '\\' if quoted => text.extend(characters.next()),
            other if quoted => text.push(other),
            _ => {}
        }
    }
    text
}

#[test]
fn a_joined_filter_matches_what_any_of_its_expressions_does_and_nothing_else() {
    let checkout = Path::new("/work/my app (1)");
    let writable = [
        PathBuf::from("/scratch"),
        PathBuf::from("/work/my app (1)/nested"),
        PathBuf::from("/scratch2/été"),
    ];
    let places = PathPlaces::new(checkout, Some(Path::new("/home/me")), &writable);
    let globs = [
        "**/*.pem",
        "**/*.p12",
        "**/keys/**",
        "keys",
        "keys/deep/*",
        "db/**/*.sql",
        "db/**/*.sqlite",
        "~/notes/*",
        "~",
        "/scratch/x",
        "été/*.é",
        "a+b/[c]*",
        ".",
    ]
    .map(|glob| {
        let glob = PathGlob::parse(glob).expect("a glob");
        glob.resolve(&places).expect("resolves")
    });
    let folders = [
        "/work/my app (1)",
        "/scratch",
        "/scratch2/été",
        "/home/me",
        "/",
        "/work",
    ];
    let names = [
        "",
        "/k.pem",
        "/a/k.p12",
        "/a/k.p1",
        "/keys",
        "/keys/deep/x",
        "/a/keys/x",
        "/keysx",
        "/db/a/b.sql",
        "/db/b.sqlite",
        "/db/b.sqlit",
        "/notes/a",
        "/notes/a/b",
        "/x",
        "/xx",
        "/été/a.é",
        "/a+b/[c]d",
        "/aab/c",
        "2/été/k.pem",
        "/line\nbreak.pem",
    ];

    for chosen in 1..1_usize << globs.len() {
        // Every pair, and every larger set of one shape: enough to mix groups.
        if chosen.count_ones() > 2 && chosen % 97 != 0 {
            continue;
        }
        let matchers: Vec<_> = globs
            .iter()
            .enumerate()
            .filter_map(|(n, glob)| (chosen >> n & 1 == 1).then_some(glob))
            .collect();
        let sources = matchers.iter().flat_map(|glob| glob.sources());
        let roots = ["/[wW][oO][rR][kK]", "/[sS]", "/work", "/s"].map(str::to_owned);
        let joined = read(&filter(sources.map(String::as_str), &roots));
        let joined = RegexBuilder::new(&joined)
            .dot_matches_new_line(true)
            .build()
            .expect("a joined expression");
        for folder in folders {
            for name in names {
                let path = format!("{folder}{name}");
                let any = matchers.iter().any(|glob| glob.is_match(Path::new(&path)));
                assert_eq!(joined.is_match(&path), any, "{path:?} under {joined}");
            }
        }
    }
}

#[test]
fn what_several_expressions_begin_with_is_said_once() {
    let sources = [
        "^/w/a/x$", "^/w/a/y$", "^/w/a$", "^/s/a/x$", "^/s/a/y$", "^/s/a$",
    ];
    let roots = ["/w".to_owned(), "/s".to_owned()];

    assert_eq!(filter(sources, &roots), "(regex \"^(/(s|w)/a(/(x|y))?)$\")");
}

#[test]
fn an_expression_is_only_split_between_whole_pieces() {
    let sources = [
        "^/[aA]\\.(/.*)?$",
        "^/[aA]\\+[^/]*x$",
        "^/[aA][^/]*$",
        "^/[bB]$",
    ];

    assert_eq!(
        read(&filter(sources, &[])),
        "^(/([aA]([^/]*|\\+[^/]*x|\\.(/.*)?)|[bB]))$"
    );
}

#[test]
fn a_string_too_long_for_the_profile_reader_is_given_in_pieces() {
    assert_eq!(quoted("a\"b\\"), "\"a\\\"b\\\\\"");

    let long = format!("{}é{}\\\"end", "a".repeat(1022), "b".repeat(2000));
    let pieces = quoted(&long);
    assert!(pieces.starts_with("(string-append \"aaa"), "{pieces}");
    assert_eq!(read(&pieces), long);
    let longest = pieces.split("\" \"").map(str::len).max();
    assert!(longest < Some(LONGEST_STRING + 30), "{longest:?}");
}

#[test]
fn thousands_of_nested_beginnings_do_not_exhaust_the_stack() {
    let sources: Vec<String> = (1..3000).map(|n| format!("^/{}$", "a".repeat(n))).collect();
    let joined = read(&filter(sources.iter().map(String::as_str), &[]));
    assert!(joined.contains("aaa"));
}
