use super::markdown::Page;
use super::*;

/// The case the site's converter is held to as well.
const SOURCE: &str = include_str!("../../../testing/docs-markdown/components.mdx");
const EXPECTED: &str = include_str!("../../../testing/docs-markdown/components.md");

#[test]
fn a_page_with_every_component_becomes_the_markdown_the_site_publishes() {
    assert_eq!(Page::parse(SOURCE).text(), EXPECTED);
}

/// Every page this binary carries, so a component neither converter knows is
/// found here rather than read by a person or a model.
#[test]
fn no_page_keeps_a_component_tag() {
    for (name, page) in manual() {
        let text = page.text();
        let mut fenced = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if fenced {
                continue;
            }
            // Inline code is prose about tags, not a tag.
            let prose: String = line.split('`').step_by(2).collect();
            let tag = prose
                .split('<')
                .skip(1)
                .any(|rest| rest.trim_start_matches('/').starts_with(char::is_uppercase));
            assert!(!tag, "{name} keeps a component tag: {line}");
        }
        assert!(!page.title.is_empty(), "{name} has no title");
    }
}

#[test]
fn the_list_names_every_page_that_is_not_hidden_in_reading_order() {
    let text = list(&manual());

    assert!(text.starts_with("PAGE"), "{text}");
    let at = |page: &str| {
        text.find(&format!("\n{page} "))
            .unwrap_or_else(|| panic!("{page} is not listed"))
    };
    assert!(at("start/what-is-servo") < at("use/sessions"));
    assert!(at("use/sessions") < at("reference/commands/run"));
    // A page's children follow it, whatever their own order among themselves.
    let names: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    let overview = names
        .iter()
        .position(|name| *name == "reference/commands")
        .expect("the overview is listed");
    let children = names
        .iter()
        .filter(|name| name.starts_with("reference/commands/"))
        .count();
    assert!(children > 1);
    assert!(
        names[overview + 1..=overview + children]
            .iter()
            .all(|name| name.starts_with("reference/commands/")),
        "{names:?}"
    );
    assert!(
        !text.contains("\nreference/help "),
        "a hidden page is listed"
    );
}

#[test]
fn a_page_is_found_by_name_by_site_address_and_by_an_unshared_last_part() {
    let manual = manual();
    for (query, page) in [
        ("use/sessions", "use/sessions"),
        ("/docs/use/sessions/", "use/sessions"),
        ("docs/use/sessions.md", "use/sessions"),
        ("/docs/install/", "start/install"),
        ("install", "start/install"),
        ("/reference/commands/run/#options", "reference/commands/run"),
        ("reference/help", "reference/help"),
        ("first-session", "start/first-session"),
    ] {
        let found = find(&manual, query).unwrap_or_else(|fail| panic!("{query}: {fail}"));
        assert_eq!(found.0, page, "{query}");
    }
}

#[test]
fn a_name_no_page_has_and_one_several_share_are_refused_with_what_to_do() {
    let manual = manual();
    for query in ["no-such-page", "", "/", "#anchor"] {
        let fail = find(&manual, query).err().expect("nothing is found");
        assert!(fail.message().contains("there is no docs page"), "{fail}");
    }
    let fail = find(&manual, "mcp").err().expect("several pages share it");
    assert!(fail.message().contains("more than one"), "{fail}");
    assert!(fail.message().contains("reference/commands/mcp"), "{fail}");
}

#[test]
fn a_search_numbers_lines_as_the_page_prints_them() {
    let manual = manual();
    let found = grep(&manual, "SERVO DOCS --GREP").expect("the docs describe it");

    let first = found.lines().next().expect("a match");
    let mut parts = first.splitn(3, ':');
    let (name, number) = (parts.next().unwrap(), parts.next().unwrap());
    let number: usize = number.parse().expect("a line number");
    let (_, page) = find(&manual, name).expect("the page");
    let line = page.text().lines().nth(number - 1).unwrap().to_lowercase();
    assert!(line.contains("servo docs --grep"), "{first}");
}

#[test]
fn a_broad_search_is_cut_off_and_says_how_much_is_left() {
    let found = grep(&manual(), "the").expect("matches");

    assert_eq!(found.lines().count(), GREP_LIMIT + 1);
    assert!(found.lines().last().unwrap().starts_with("... and "));
}

#[test]
fn a_search_that_matches_nothing_is_a_failure() {
    let fail = grep(&manual(), "qqqqzzzz").expect_err("nothing holds it");

    assert!(fail.message().contains("no docs page holds"), "{fail}");
}
