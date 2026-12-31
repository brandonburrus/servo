use super::*;

/// A number is written in one way, and is not longer than a repository can have it.
#[test]
fn a_hash_name_is_a_whole_number() {
    let named = |written: &str| NameSign::number(written);
    assert_eq!(named("#1"), Some(1));
    assert_eq!(named("#123"), Some(123));
    assert_eq!(named("#4294967295"), Some(u32::MAX));
    for other in [
        "",
        "#",
        "123",
        "#0",
        "#0123",
        "#+1",
        "#-1",
        "#1a",
        "#1 ",
        "# 1",
        "##1",
        "#4294967296",
        "#99999999999999999999",
        "#\u{661}",
    ] {
        assert_eq!(named(other), None, "{other:?}");
    }
}

/// An `&` is common in ordinary text, so little of what can follow one is a name.
#[test]
fn an_and_names_a_title_in_quotes_or_an_id() {
    let named = |written: &str| NameSign::session(written).map(|end| written[..end].to_owned());
    for (written, name) in [
        ("&\"Rate limiter\"", "&\"Rate limiter\""),
        ("&\"Rate limiter\", which", "&\"Rate limiter\""),
        ("&\"é\"s", "&\"é\""),
        ("&01K3TA", "&01K3TA"),
        ("&01k3ta.", "&01k3ta"),
        ("&01K3 is", "&01K3"),
    ] {
        assert_eq!(named(written).as_deref(), Some(name), "{written}");
    }
    for other in [
        "",
        "&",
        "&&",
        "& b",
        "&amp;",
        "&\"\"",
        "&\" \"",
        "&\"open",
        "&\"two\nlines\"",
        "&01K",
        "&01K3-TA",
        "&01K3é",
        "&1234",
        "&000000000000000000000000000",
        "01K3TA",
    ] {
        assert_eq!(named(other), None, "{other:?}");
    }
}
