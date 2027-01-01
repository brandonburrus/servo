use super::*;

#[test]
fn what_cannot_be_seen_is_spelled_out() {
    assert_eq!(
        spelled("a\u{202e}b\u{1b}[0m\nc"),
        "a\\u{202e}b\\u{1b}[0m\nc"
    );
    assert_eq!(spelled("plain words"), "plain words");
}

#[test]
fn a_block_has_a_longer_fence_than_what_it_holds() {
    assert_eq!(block("a\n", "sh"), "```sh\na\n```");
    assert_eq!(block("````\nx", ""), "`````\n````\nx\n`````");
}

#[test]
fn code_within_a_line_cannot_be_left() {
    assert_eq!(code("a"), "`a`");
    assert_eq!(code("a`b"), "``a`b``");
    assert_eq!(code("`a`"), "`` `a` ``");
    assert_eq!(code(" "), "`   `");
    assert_eq!(code("a\nb\u{200b}"), "`a b\\u{200b}`");
}

#[test]
fn a_sentence_is_no_markdown() {
    assert_eq!(
        plain("[a](b) *c* <d> `e` \u{7}"),
        "\\[a\\](b) \\*c\\* \\<d\\> \\`e\\` \\\\u{7}"
    );
}

#[test]
fn a_hint_is_a_sentence_of_its_own() {
    assert_eq!(
        with_hint("it broke", Some("try again")),
        "it broke. Try again"
    );
    assert_eq!(with_hint("It broke!\n", Some("Wait")), "It broke! Wait");
    assert_eq!(with_hint("it broke", Some(" ")), "it broke");
    assert_eq!(with_hint("it broke", None), "it broke");
}

#[test]
fn an_error_keeps_its_hint_and_no_number_of_servo() {
    let error = RpcError::of(
        servo_agent_plugin_sdk::ErrorCode::NotFound,
        "no such thing",
        "look",
    );
    let error = for_editor(&error);
    assert_eq!(error.code, INTERNAL);
    assert_eq!(error.message, "no such thing. Look");
    assert!(error.data.is_none());
}

#[test]
fn a_path_starts_at_the_home_folder() {
    let home = std::env::var("HOME").expect("a home folder");
    assert_eq!(short(Path::new(&home)), "~");
    assert_eq!(short(&Path::new(&home).join("a/b")), "~/a/b");
    assert_eq!(short(Path::new("/elsewhere/a")), "/elsewhere/a");
}
