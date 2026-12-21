//! What the command prints: tool listings, tool help, and call results.

use std::fmt::Write as _;

use rmcp::model::{CallToolResult, ContentBlock, ResourceContents, Tool};
use serde_json::{Value, json};

use crate::args;
use crate::escape::{escape, escape_json, escape_line};

/// The longest description a listing line carries.
const LISTING_WIDTH: usize = 100;

/// A tool's one-line description for a listing: its first line, cut to fit.
fn one_line(description: Option<&str>) -> String {
    let first = description
        .and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or("");
    let shown = if first.chars().count() <= LISTING_WIDTH {
        first.to_owned()
    } else {
        let cut: String = first.chars().take(LISTING_WIDTH - 3).collect();
        format!("{}...", cut.trim_end())
    };
    escape(&shown).into_owned()
}

/// One line per tool, `(name, description)`: sorted by name, the descriptions aligned
/// two spaces after the longest name, each cut to its first line.
///
/// Shared by the command and by `servo mcp tools`, so the two list a server the same way.
pub(crate) fn tool_lines<'a>(
    tools: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> String {
    let mut sorted: Vec<(&str, Option<&str>)> = tools.into_iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let lines: Vec<(String, String)> = sorted
        .into_iter()
        .map(|(name, description)| (escape_line(name), one_line(description)))
        .collect();
    let width = lines
        .iter()
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for (name, description) in lines {
        if description.is_empty() {
            let _ = writeln!(out, "{name}");
        } else {
            let _ = writeln!(out, "{name:<width$}  {description}");
        }
    }
    out
}

/// The listing `mcp-<server>` prints: a header, then one line per tool.
///
/// `with_usage` adds the usage block `--help` shows.
pub(crate) fn tool_list(server: &str, transport: &str, tools: &[Tool], with_usage: bool) -> String {
    let server = escape_line(server);
    let transport = escape_line(transport);
    let mut out = String::new();
    let count = match tools.len() {
        1 => "1 tool".to_owned(),
        n => format!("{n} tools"),
    };
    let _ = writeln!(out, "{server}: {transport} server, {count}");
    if !tools.is_empty() {
        out.push('\n');
    }
    out.push_str(&tool_lines(
        tools
            .iter()
            .map(|tool| (tool.name.as_ref(), tool.description.as_deref())),
    ));
    if with_usage {
        let command = format!("mcp-{server}");
        let _ = write!(
            out,
            "\nUsage:\n  \
             {command} <tool> --help                 show a tool's description and input schema\n  \
             {command} <tool> --json '<object>'      call a tool with a JSON object\n  \
             {command} <tool> --json -               call a tool with a JSON object from stdin\n  \
             {command} <tool> --<property> <value>   call a tool with scalar properties\n"
        );
    }
    out
}

/// The help `mcp-<server> <tool> --help` prints.
pub(crate) fn tool_help(server: &str, tool: &Tool) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "mcp-{} {}",
        escape_line(server),
        escape_line(&tool.name)
    );
    if let Some(title) = tool.title.as_deref().filter(|title| !title.is_empty()) {
        let _ = writeln!(out, "{}", escape_line(title));
    }
    if let Some(description) = tool
        .description
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        let _ = write!(out, "\n{}\n", escape(description.trim_end()));
    }
    let flags = args::flags(&tool.input_schema);
    if !flags.is_empty() {
        out.push_str("\nFlags:\n");
        let heads: Vec<String> = flags
            .iter()
            .map(|flag| {
                let placeholder = flag.placeholder();
                format!(
                    "--{} {}",
                    escape_line(&flag.name),
                    escape_line(&placeholder)
                )
            })
            .collect();
        let width = heads
            .iter()
            .map(|head| head.chars().count())
            .max()
            .unwrap_or(0);
        for (flag, head) in flags.iter().zip(heads) {
            let mut line = format!("  {head:<width$}");
            if flag.required {
                line.push_str("  (required)");
            }
            if let Some(text) = one_line(flag.description.as_deref())
                .strip_prefix("")
                .filter(|t| !t.is_empty())
            {
                let _ = write!(line, "  {text}");
            }
            let _ = writeln!(out, "{}", line.trim_end());
        }
    }
    let schema = serde_json::to_string_pretty(&Value::Object((*tool.input_schema).clone()))
        .expect("a JSON object serializes");
    let _ = write!(out, "\nInput schema:\n{}\n", escape_json(&schema));
    out
}

/// A tool call's result, as the bytes for stdout and stderr and the exit code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Rendered {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

/// Print a result the way the spec says: text as text, other blocks as one JSON line
/// each with binary payloads elided, structured content as JSON when no text was
/// printed, and `isError` as exit code 1 with the content on stderr.
pub(crate) fn result(result: &CallToolResult) -> Rendered {
    let mut body = String::new();
    let mut printed_text = false;
    for block in &result.content {
        match block {
            ContentBlock::Text(text) => {
                push_line(&mut body, &escape(&text.text));
                printed_text = true;
            }
            ContentBlock::Resource(embedded) => match &embedded.resource {
                ResourceContents::TextResourceContents { text, .. } => {
                    push_line(&mut body, &escape(text));
                    printed_text = true;
                }
                ResourceContents::BlobResourceContents { uri, mime_type, blob, .. } => {
                    push_line(
                        &mut body,
                        &escape_json(
                            &json!({
                                "type": "resource",
                                "uri": uri,
                                "mimeType": mime_type,
                                "blob": elided(blob),
                            })
                            .to_string(),
                        ),
                    );
                }
                #[allow(unreachable_patterns)]
                _ => push_line(&mut body, &json_of(block)),
            },
            ContentBlock::Image(image) => push_line(
                &mut body,
                &escape_json(
                    &json!({ "type": "image", "mimeType": image.mime_type, "data": elided(&image.data) })
                        .to_string(),
                ),
            ),
            ContentBlock::Audio(audio) => push_line(
                &mut body,
                &escape_json(
                    &json!({ "type": "audio", "mimeType": audio.mime_type, "data": elided(&audio.data) })
                        .to_string(),
                ),
            ),
            other => push_line(&mut body, &json_of(other)),
        }
    }
    if !printed_text && let Some(structured) = &result.structured_content {
        let pretty = serde_json::to_string_pretty(structured).expect("a JSON value serializes");
        push_line(&mut body, &escape_json(&pretty));
    }
    if result.is_error == Some(true) {
        let stderr = if body.is_empty() {
            "the tool reported an error and said nothing more\n".to_owned()
        } else {
            body
        };
        return Rendered {
            stdout: String::new(),
            stderr,
            exit_code: 1,
        };
    }
    Rendered {
        stdout: body,
        stderr: String::new(),
        exit_code: 0,
    }
}

fn push_line(out: &mut String, text: &str) {
    out.push_str(text);
    if !text.ends_with('\n') {
        out.push('\n');
    }
}

fn json_of(block: &ContentBlock) -> String {
    escape_json(&serde_json::to_string(block).unwrap_or_else(|_| "{}".to_owned())).into_owned()
}

/// A base64 payload as the note that stands in for it.
fn elided(base64: &str) -> String {
    let padding = base64
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'=')
        .count();
    let bytes = (base64.len() / 4 * 3).saturating_sub(padding);
    format!("<{bytes} bytes elided>")
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn tool_help_shows_the_description_flags_and_the_schema() {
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
        assert!(text.contains("\nInput schema:\n{"));
        assert!(text.contains("\"required\": ["));
    }

    #[test]
    fn tool_help_without_flags_omits_the_flags_section() {
        let text = tool_help("a", &tool("t", None, json!({ "type": "object" })));
        assert!(!text.contains("Flags:"));
        assert!(text.contains("Input schema:"));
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
                }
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
}
