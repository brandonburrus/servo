//! What the command prints: tool listings, tool help, and call results.

use std::borrow::Cow;
use std::fmt::Write as _;

use rmcp::model::{CallToolResult, ContentBlock, ResourceContents, Tool};
use serde_json::{Value, json};

use crate::args;
use crate::command::read_only_refusal;
use crate::escape::{escape, escape_json, escape_line};

/// The longest description a listing line carries.
const LISTING_WIDTH: usize = 100;

/// The most tool lines one listing prints before pointing at `--grep`.
const LISTING_LIMIT: usize = 40;

/// What stands before the description of a tool a read-only session cannot call.
const REFUSED: &str = "[refused]";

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
#[cfg(test)]
pub(crate) fn tool_list(server: &str, transport: &str, tools: &[Tool], with_usage: bool) -> String {
    tool_list_matching(server, transport, tools, false, with_usage, None)
}

/// The listing, optionally narrowed to tools whose name or description contains
/// `grep` (case-insensitively). At most [`LISTING_LIMIT`] tools are printed, with
/// the remaining count and the `--grep` hint after them. `read_only` marks the tools a
/// read-only session cannot call.
pub(crate) fn tool_list_matching(
    server: &str,
    transport: &str,
    tools: &[Tool],
    read_only: bool,
    with_usage: bool,
    grep: Option<&str>,
) -> String {
    let server = escape_line(server);
    let transport = escape_line(transport);
    let mut out = String::new();
    let total = tools.len();
    let mut matched: Vec<&Tool> = tools
        .iter()
        .filter(|tool| {
            grep.is_none_or(|pattern| {
                let pattern = pattern.to_lowercase();
                tool.name.to_lowercase().contains(&pattern)
                    || tool
                        .description
                        .as_deref()
                        .is_some_and(|description| description.to_lowercase().contains(&pattern))
            })
        })
        .collect();
    matched.sort_by(|a, b| a.name.cmp(&b.name));
    let shown = matched.len().min(LISTING_LIMIT);
    let count = match (grep, total) {
        (Some(_), _) => format!("{} of {} tools", matched.len(), total),
        (None, 1) => "1 tool".to_owned(),
        (None, n) => format!("{n} tools"),
    };
    let _ = writeln!(out, "{server}: {transport} server, {count}");
    let refused = |tool: &Tool| read_only && read_only_refusal(tool).is_some();
    if matched.iter().take(shown).any(|tool| refused(tool)) {
        let _ = writeln!(
            out,
            "{REFUSED} marks a tool this read-only session cannot call"
        );
    }
    if !matched.is_empty() {
        out.push('\n');
    }
    let lines: Vec<(&str, Option<Cow<'_, str>>)> = matched
        .iter()
        .take(shown)
        .map(|tool| {
            let text = tool.description.as_deref();
            let description = if refused(tool) {
                let text = text.unwrap_or_default().trim_start();
                Some(Cow::Owned(format!("{REFUSED} {text}")))
            } else {
                text.map(Cow::Borrowed)
            };
            (tool.name.as_ref(), description)
        })
        .collect();
    out.push_str(&tool_lines(
        lines
            .iter()
            .map(|(name, description)| (*name, description.as_deref())),
    ));
    if matched.len() > shown {
        let _ = writeln!(
            out,
            "\n... and {} more; run mcp-{server} --grep <pattern> to narrow the list",
            matched.len() - shown
        );
    }
    if with_usage {
        let command = format!("mcp-{server}");
        let _ = write!(
            out,
            "\nUsage:\n  \
             {command} --grep <pattern>              list tools whose name or description matches\n  \
             {command} <tool> --help                 show a tool's description and input schema\n  \
             {command} <tool> --json '<object>'      call a tool with a JSON object\n  \
             {command} <tool> --json -               call a tool with a JSON object from stdin\n  \
             {command} --<property> <value>          call a tool with scalar properties\n"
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
    if args::has_unflag_reachable_property(&tool.input_schema) {
        let schema = serde_json::to_string_pretty(&Value::Object((*tool.input_schema).clone()))
            .expect("a JSON object serializes");
        let _ = write!(out, "\nInput schema:\n{}\n", escape_json(&schema));
    }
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
mod tests;
