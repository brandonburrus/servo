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
