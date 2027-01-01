use super::*;
use servo_agent_plugin_sdk::reference_block;

#[test]
fn a_resource_that_a_prompt_holds_is_a_block() {
    let guide = ResourceContents::text("# Money\n\nRound once.", "guide://money");
    assert_eq!(uri_of(&guide), Some("guide://money"));
    let guide = reference(
        "docs",
        "guide://money",
        Some("Money and rounding"),
        &[guide],
    );
    assert_eq!(
        reference_block(&guide),
        "\n\n<resource server=\"docs\" uri=\"guide://money\" title=\"Money and rounding\">\n\
         # Money\n\nRound once.\n</resource>"
    );
}

#[test]
fn data_that_is_not_text_is_only_named() {
    let logo = ResourceContents::BlobResourceContents {
        uri: "guide://logo".to_owned(),
        mime_type: Some("image/png".to_owned()),
        blob: "iVBORw0KGgo=".to_owned(),
        meta: None,
    };
    let contents = [logo];
    assert_eq!(
        reference_block(&reference("docs", "guide://logo", Some("logo"), &contents)),
        "\n\n<resource server=\"docs\" uri=\"guide://logo\" title=\"logo\" type=\"image/png\" \
         size=\"8 bytes\"/>"
    );
    assert_eq!(text(&contents, &[]), "[image/png, 8 bytes, not read]");
}
