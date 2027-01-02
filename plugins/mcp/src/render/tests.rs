use serde_json::Value;

use super::{result as printed, *};

fn result(result: &CallToolResult) -> Rendered {
    printed(result, &[])
}
use std::sync::Arc;

fn tool(name: &str, description: Option<&str>, schema: Value) -> Tool {
    Tool::new(
        name.to_owned(),
        description.map(str::to_owned).unwrap_or_default(),
        Arc::new(schema.as_object().cloned().expect("an object")),
    )
}

fn call(content: Vec<ContentBlock>) -> CallToolResult {
    CallToolResult::success(content)
}

#[test]
fn a_listing_names_the_server_and_sorts_its_tools_with_aligned_descriptions() {
    let tools = [
        tool("list_issues", Some("List issues.\nMore detail."), json!({})),
        tool("create", Some("Create one."), json!({})),
    ];
    let text = tool_list("github", "stdio", &tools, false);
    assert_eq!(
        text,
        "github: stdio server, 2 tools\n\ncreate       Create one.\nlist_issues  List issues.\n"
    );
}

#[test]
fn a_listing_counts_one_tool_in_the_singular_and_none_plainly() {
    assert!(
        tool_list("a", "http", &[tool("t", None, json!({}))], false)
            .starts_with("a: http server, 1 tool\n")
    );
    assert_eq!(
        tool_list("a", "sse", &[], false),
        "a: sse server, 0 tools\n"
    );
}

#[test]
fn a_tool_without_a_description_is_listed_by_name_alone() {
    let text = tool_list("a", "stdio", &[tool("bare", None, json!({}))], false);
    assert!(text.ends_with("\nbare\n"));
}

#[test]
fn a_long_description_is_cut_to_the_listing_width_with_an_ellipsis() {
    let long = "word ".repeat(40);
    let text = tool_list("a", "stdio", &[tool("t", Some(&long), json!({}))], false);
    let line = text.lines().last().unwrap();
    assert!(line.ends_with("..."));
    assert!(line.chars().count() <= LISTING_WIDTH + 3);
}

#[test]
fn help_adds_the_usage_block_to_the_listing() {
    let text = tool_list("github", "stdio", &[], true);
    assert!(text.contains("Usage:"));
    assert!(text.contains("mcp-github <tool> --json -"));
}

#[test]
fn tool_help_shows_the_description_and_flags_without_the_schema_when_flags_reach_every_property() {
    let schema = json!({
        "type": "object",
        "required": ["owner"],
        "properties": {
            "owner": { "type": "string", "description": "Who owns it" },
            "state": { "type": "string", "enum": ["open", "closed"] }
        }
    });
    let mut t = tool("list", Some("List things."), schema);
    t.title = Some("List Things".into());
    let text = tool_help("github", &t);
    assert!(text.starts_with("mcp-github list\nList Things\n\nList things.\n"));
    assert!(text.contains("--owner <string>"));
    assert!(text.contains("(required)  Who owns it"));
    assert!(text.contains("--state <open|closed>"));
    assert!(!text.contains("Input schema:"), "{text}");
}

#[test]
fn tool_help_prints_the_schema_when_a_property_is_not_flag_reachable() {
    let schema = json!({
        "type": "object",
        "properties": {
            "owner": { "type": "string" },
            "filters": { "type": "object", "properties": { "state": { "type": "string" } } }
        },
        "required": ["owner"]
    });
    let text = tool_help("github", &tool("list", None, schema));
    assert!(text.contains("--owner <string>"));
    assert!(!text.contains("--filters"), "{text}");
    assert!(text.contains("\nInput schema:\n{"), "{text}");
    assert!(text.contains("\"filters\": {"), "{text}");
}

#[test]
fn tool_help_without_flags_omits_the_flags_section_and_a_schema_all_flags_would_cover() {
    let text = tool_help("a", &tool("t", None, json!({ "type": "object" })));
    assert!(!text.contains("Flags:"));
    assert!(!text.contains("Input schema:"), "{text}");
}

fn many_tools(count: usize) -> Vec<Tool> {
    (0..count)
        .map(|index| {
            tool(
                &format!("tool-{index:03}"),
                Some("A generated tool."),
                json!({}),
            )
        })
        .collect()
}

#[test]
fn a_long_listing_is_capped_and_points_at_grep() {
    let text = tool_list("srv", "stdio", &many_tools(100), false);
    assert!(text.starts_with("srv: stdio server, 100 tools\n\n"));
    let lines: Vec<&str> = text.lines().collect();
    let listed = lines[2..]
        .iter()
        .filter(|line| line.starts_with("tool-"))
        .count();
    assert_eq!(listed, LISTING_LIMIT);
    assert!(
        text.contains(
            "... and 60 more; run mcp-srv --grep <pattern> to narrow the list, or mcp-srv --all"
        ),
        "{text}"
    );
    assert!(text.contains("tool-039"));
    assert!(!text.contains("tool-040"));
}

fn grep(pattern: &str) -> Narrow<'_> {
    Narrow {
        grep: Some(pattern),
        all: false,
    }
}

#[test]
fn all_lists_every_tool_past_the_cap() {
    let narrow = Narrow {
        grep: None,
        all: true,
    };
    let text = tool_list_matching(
        "srv",
        "stdio",
        (&many_tools(100), 0, None),
        &|_| false,
        false,
        narrow,
    );

    assert!(text.contains("tool-099"), "{text}");
    assert!(!text.contains("more;"), "{text}");
}

#[test]
fn a_grep_that_matches_nothing_offers_the_closest_names() {
    let tools = [
        tool("create_issue", Some("Open one."), json!({})),
        tool("list_issues", Some("Show them."), json!({})),
        tool("search_code", Some("Look through files."), json!({})),
    ];
    let text = tool_list_matching(
        "gh",
        "http",
        (&tools, 0, None),
        &|_| false,
        false,
        grep("isue"),
    );

    assert!(
        text.ends_with("Nothing matches \"isue\". Close names: create_issue, list_issues\n"),
        "{text}"
    );
}

#[test]
fn a_grep_close_to_no_name_points_at_all() {
    let tools = [tool("search_code", None, json!({}))];
    let text = tool_list_matching(
        "gh",
        "http",
        (&tools, 0, None),
        &|_| false,
        false,
        grep("zzzz\u{1b}"),
    );

    assert!(
        text.ends_with("Run mcp-gh --all to list every tool.\n"),
        "{text}"
    );
    assert!(!text.contains('\u{1b}'), "the pattern is escaped: {text:?}");
}

#[test]
fn grep_narrows_the_listing_case_insensitively_by_name_and_description() {
    let tools = [
        tool("ReadFile", Some("Read a file."), json!({})),
        tool("write_file", Some("Write a FILE."), json!({})),
        tool("search", Some("Find things."), json!({})),
    ];
    let text = tool_list_matching(
        "srv",
        "stdio",
        (&tools, 0, None),
        &|_| false,
        false,
        grep("file"),
    );
    assert!(
        text.starts_with("srv: stdio server, 2 of 3 tools\n\n"),
        "{text}"
    );
    assert!(text.contains("ReadFile"));
    assert!(text.contains("write_file"));
    assert!(!text.contains("search"));
}

#[test]
fn a_capped_grep_listing_still_reports_the_number_matching() {
    let text = tool_list_matching(
        "srv",
        "stdio",
        (&many_tools(100), 0, None),
        &|_| false,
        false,
        grep("generated"),
    );
    assert!(text.starts_with("srv: stdio server, 100 of 100 tools\n\n"));
    assert!(
        text.contains(
            "... and 60 more; run mcp-srv --grep <pattern> to narrow the list, or mcp-srv --all"
        ),
        "{text}"
    );
}

#[test]
fn a_read_only_listing_marks_what_cannot_be_called_and_says_what_the_mark_means() {
    let tools = [
        tool("read", Some("Read it."), json!({})),
        tool("write", Some("\n  Write it.\nMore."), json!({})),
        tool("bare", None, json!({})),
    ];

    assert_eq!(
        tool_list_matching(
            "srv",
            "stdio",
            (&tools, 0, None),
            &|tool| tool.name != "read",
            false,
            Narrow::default()
        ),
        "srv: stdio server, 3 tools\n\
         [refused] marks a tool this read-only session cannot call\n\n\
         bare   [refused]\n\
         read   Read it.\n\
         write  [refused] Write it.\n"
    );
}

#[test]
fn a_read_only_listing_with_nothing_to_mark_does_not_explain_the_mark() {
    let tools = [
        tool("read", Some("Read it."), json!({})),
        tool("write", None, json!({})),
    ];

    assert_eq!(
        tool_list_matching(
            "srv",
            "stdio",
            (&tools, 0, None),
            &|tool| tool.name != "read",
            false,
            grep("read")
        ),
        "srv: stdio server, 1 of 2 tools\n\nread  Read it.\n"
    );
    assert_eq!(
        tool_list_matching(
            "srv",
            "stdio",
            (&[], 0, None),
            &|_| true,
            false,
            Narrow::default()
        ),
        "srv: stdio server, 0 tools\n"
    );
}

#[test]
fn text_blocks_print_in_order_each_on_its_own_line() {
    let out = result(&call(vec![
        ContentBlock::text("one"),
        ContentBlock::text("two\n"),
    ]));
    assert_eq!(out.stdout, "one\ntwo\n");
    assert_eq!(out.exit_code, 0);
    assert!(out.stderr.is_empty());
}

#[test]
fn an_embedded_text_resource_prints_as_text() {
    let out = result(&call(vec![ContentBlock::embedded_text(
        "file:///a",
        "contents",
    )]));
    assert_eq!(out.stdout, "contents\n");
}

#[test]
fn an_image_prints_one_json_line_with_the_payload_elided() {
    let out = result(&call(vec![ContentBlock::image("aGVsbG8=", "image/png")]));
    let line: Value = serde_json::from_str(out.stdout.trim()).expect("one JSON line");
    assert_eq!(line["type"], "image");
    assert_eq!(line["mimeType"], "image/png");
    assert_eq!(line["data"], "<5 bytes elided>");
    assert!(!out.stdout.contains("aGVsbG8"));
}

#[test]
fn audio_and_a_blob_resource_are_elided_the_same_way() {
    let out = result(&call(vec![
        ContentBlock::audio("QUJD", "audio/wav"),
        ContentBlock::resource(ResourceContents::BlobResourceContents {
            uri: "file:///b".into(),
            mime_type: Some("application/pdf".into()),
            blob: "QUI=".into(),
            meta: None,
        }),
    ]));
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(lines[0].contains("<3 bytes elided>"));
    assert!(lines[1].contains("<2 bytes elided>"));
    assert!(lines[1].contains("file:///b"));
}

#[test]
fn structured_content_prints_only_when_no_text_was_printed() {
    let mut only = call(vec![]);
    only.structured_content = Some(json!({ "n": 1 }));
    assert_eq!(result(&only).stdout, "{\n  \"n\": 1\n}\n");

    let mut both = call(vec![ContentBlock::text("mirror")]);
    both.structured_content = Some(json!({ "n": 1 }));
    assert_eq!(result(&both).stdout, "mirror\n");
}

#[test]
fn an_error_result_goes_to_stderr_with_exit_code_one() {
    let out = result(&CallToolResult::error(vec![ContentBlock::text("it broke")]));
    assert_eq!(out.exit_code, 1);
    assert_eq!(out.stderr, "it broke\n");
    assert!(out.stdout.is_empty());
}

#[test]
fn an_error_result_with_no_content_still_says_something() {
    let out = result(&CallToolResult::error(vec![]));
    assert_eq!(out.exit_code, 1);
    assert!(out.stderr.contains("reported an error"));
}

#[test]
fn a_resource_link_prints_as_one_json_line() {
    let link = ContentBlock::resource_link(rmcp::model::Resource::new("file:///x", "x"));
    let out = result(&call(vec![link]));
    let line: Value = serde_json::from_str(out.stdout.trim()).expect("one JSON line");
    assert_eq!(line["uri"], "file:///x");
}

#[test]
fn server_controls_in_listings_are_spelled_and_one_line() {
    let tools = [tool(
        "bad\nname\u{1b}[31m",
        Some("first\u{202e} line\nsecond"),
        json!({}),
    )];
    let text = tool_list("srv\u{9b}", "stdio", &tools, false);
    assert!(text.contains("srv\\u{9b}: stdio server"), "{text:?}");
    assert!(text.contains("bad name\\u{1b}[31m"), "{text:?}");
    assert!(text.contains("first\\u{202e} line"), "{text:?}");
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains('\u{202e}'), "{text:?}");
    assert!(!text.contains('\u{9b}'), "{text:?}");
}

#[test]
fn tool_help_keeps_paragraphs_and_tabs_but_spells_unsafe_text() {
    let schema = json!({
        "type": "object",
        "properties": {
            "mode": {
                "type": "string",
                "enum": ["a\nb", "c\u{1b}d", "e\u{202e}f"],
                "description": "line one\nline two"
            },
            "extra": { "type": "object", "description": "line one\nline two" }
        }
    });
    let mut t = tool(
        "tool\nname",
        Some("Paragraph\u{1b}[2J one.\n\tIndented\u{202e} two."),
        schema,
    );
    t.title = Some("Title\nseparate\u{9b}".into());
    let text = tool_help("srv\u{7}", &t);
    assert!(
        text.starts_with("mcp-srv\\u{7} tool name\nTitle separate\\u{9b}\n"),
        "{text:?}"
    );
    assert!(
        text.contains("Paragraph\\u{1b}[2J one.\n\tIndented\\u{202e} two."),
        "{text:?}"
    );
    assert!(
        text.contains("--mode <a b|c\\u{1b}d|e\\u{202e}f>"),
        "{text:?}"
    );
    assert!(
        text.contains("\"description\": \"line one\\nline two\""),
        "{text:?}"
    );
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains('\u{202e}'), "{text:?}");
}

#[test]
fn text_results_keep_newline_and_tab_and_spell_unsafe_text() {
    let out = result(&call(vec![
        ContentBlock::text("a\u{1b}[31mb\u{202e}\n\tc"),
        ContentBlock::embedded_text("file:///a", "x\u{7}\n\ty"),
    ]));
    assert_eq!(out.stdout, "a\\u{1b}[31mb\\u{202e}\n\tc\nx\\u{7}\n\ty\n");
    assert!(!out.stdout.contains('\u{1b}'));
    assert!(!out.stdout.contains('\u{202e}'));
}

#[test]
fn bidi_in_a_resource_link_is_spelled_with_the_other_server_text() {
    let mut link = rmcp::model::Resource::new("file:///x\u{202e}", "x");
    link.name = "n\u{202e}".into();
    let out = result(&call(vec![ContentBlock::resource_link(link)]));
    assert!(out.stdout.contains("\\u202e"), "{:?}", out.stdout);
    assert!(!out.stdout.contains('\u{202e}'), "{:?}", out.stdout);
    let parsed: Value = serde_json::from_str(out.stdout.trim()).expect("still valid JSON");
    assert_eq!(parsed["uri"], "file:///x\u{202e}");
}

#[test]
fn the_elided_size_accounts_for_base64_padding() {
    assert_eq!(elided(""), "<0 bytes elided>");
    assert_eq!(elided("QQ=="), "<1 bytes elided>");
    assert_eq!(elided("QUI="), "<2 bytes elided>");
    assert_eq!(elided("QUJD"), "<3 bytes elided>");
}
