use super::*;

/// The headings of `page` and how many blocks of HTML it has.
fn read(page: &str) -> (Vec<String>, usize) {
    let mut headings = Vec::new();
    let mut html = 0;
    let mut within = None;
    for event in Parser::new_ext(page, Options::ENABLE_TABLES) {
        match event {
            Event::Start(Tag::Heading { .. }) => within = Some(String::new()),
            Event::End(TagEnd::Heading(_)) => headings.extend(within.take()),
            Event::Text(text) => {
                if let Some(heading) = &mut within {
                    heading.push_str(&text);
                }
            }
            Event::Html(_) | Event::InlineHtml(_) => html += 1,
            _ => {}
        }
    }
    (headings, html)
}

#[test]
fn a_text_has_no_heading_and_swallows_nothing() {
    for text in [
        "# You",
        "  ## You ##",
        "#",
        "- # You\n\n  > ## You",
        "You\n===",
        "You\nand me\n---",
        "> You\n> ---",
        "```\nleft open\n# You",
        "~~~~ sh\n```\n# You",
        "- ```\n  left open\n\n# You",
        "<!-- hidden",
        "<details><summary>You</summary>\n\n# You",
        "<div>\n# You\n<pre>\n## You",
        "a <b>word</b> and <br/>",
        "<script>\n\n# You\n",
        "<?php\n\n<![CDATA[\n\n# You",
        "    # code\n\n# You",
        "| a |\n|---|\n| <b> |",
        "`<b>` and \\<b>",
        "#You\n---",
    ] {
        let page = format!("{}\n\n## After\n", contained(text));
        assert_eq!(
            read(&page),
            (vec!["After".to_owned()], 0),
            "{text:?}: {page}"
        );
    }
}

#[test]
fn a_text_that_holds_nothing_of_the_kind_is_left_as_it_is() {
    for text in [
        "Run `cargo test` for `Vec<String>`.\n\n- one\n- two",
        "```rust\n# not a heading\nfn a<T>() {}\n```",
        "#hashtag and 1 < 2",
        "one\n\n---\n\ntwo",
        "see <https://example.com>",
    ] {
        assert_eq!(contained(text), text);
    }
    assert_eq!(contained("# You"), "\\# You");
    assert_eq!(contained("\n\n  a\n\n"), "  a");
}

#[test]
fn a_text_that_cannot_be_escaped_is_code() {
    // Each line is HTML only once the one before it is not.
    let text = "<a>".to_owned() + &"\n<!--".repeat(40);
    let page = format!("{}\n\n## After\n", contained(&text));
    assert_eq!(read(&page), (vec!["After".to_owned()], 0), "{page}");
}

#[test]
fn a_fence_is_longer_than_any_in_the_text() {
    assert_eq!(fenced("a\n", "sh"), "```sh\na\n```");
    assert_eq!(
        fenced("```\n# You\n````\n", ""),
        "`````\n```\n# You\n````\n`````"
    );
}

#[test]
fn a_name_stays_in_its_line() {
    assert_eq!(inline("a\n# *b* <c>"), "a # \\*b\\* \\<c\\>");
    assert_eq!(code("a`b"), "``a`b``");
    assert_eq!(code("`a`"), "`` `a` ``");
    assert_eq!(quoted("a\n\nb"), "> a\n>\n> b");
}
