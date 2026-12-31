//! What the command prints: tool listings, tool help, and call results.

use servo_agent_sdk::json::sorted;
use std::borrow::Cow;
use std::fmt::Write as _;

use rmcp::model::{CallToolResult, ContentBlock, ResourceContents, Tool};
use serde_json::{Value, json};

use crate::args;
use crate::escape::{escape, escape_json, escape_line};
use crate::offers::ResourceInfo;
use crate::pictures::{Seen, is_picture};

/// The longest description a listing line carries.
const LISTING_WIDTH: usize = 100;

/// The most tool lines one listing prints before pointing at `--grep` and `--all`.
const LISTING_LIMIT: usize = 40;

/// What stands before the description of a tool a read-only session cannot call.
const REFUSED: &str = "[refused]";
/// How alike a `--grep` pattern and a tool's name, or one word of it, have to be for
/// the name to be offered when nothing matches.
const CLOSE_ENOUGH: f64 = 0.8;

/// The most names one "nothing matches" line offers.
const SUGGESTIONS: usize = 5;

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
    let narrow = Narrow::default();
    tool_list_matching(
        server,
        transport,
        (tools, 0),
        &|_| false,
        with_usage,
        narrow,
    )
}

/// Which tools a listing shows.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Narrow<'a> {
    /// Keep the tools whose name or description contains this, ignoring case.
    pub grep: Option<&'a str>,
    /// Print every tool kept, past [`LISTING_LIMIT`].
    pub all: bool,
}

/// The names closest to `pattern`, best first, for a search that found nothing.
fn close_names<'a>(pattern: &str, tools: &'a [Tool]) -> Vec<&'a str> {
    let pattern = pattern.to_lowercase();
    let mut scored: Vec<(f64, &str)> = tools
        .iter()
        .filter_map(|tool| {
            let name = tool.name.to_lowercase();
            let score = std::iter::once(name.as_str())
                .chain(name.split(['_', '-', '.']))
                .map(|word| strsim::jaro_winkler(&pattern, word))
                .fold(0.0, f64::max);
            (score >= CLOSE_ENOUGH).then_some((score, tool.name.as_ref()))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    scored
        .into_iter()
        .take(SUGGESTIONS)
        .map(|(_, name)| name)
        .collect()
}

/// The listing, narrowed as `narrow` asks. Unless every tool was asked for, at most
/// [`LISTING_LIMIT`] are printed, with the remaining count and how to see them after.
/// With the tools comes how many resources the server has, for a line that says so.
/// `refused` says which tools this session, a read-only one, cannot call.
pub(crate) fn tool_list_matching(
    server: &str,
    transport: &str,
    (tools, resources): (&[Tool], usize),
    refused: &dyn Fn(&Tool) -> bool,
    with_usage: bool,
    narrow: Narrow<'_>,
) -> String {
    let Narrow { grep, all } = narrow;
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
    let limit = if all { usize::MAX } else { LISTING_LIMIT };
    let shown = matched.len().min(limit);
    let count = match (grep, total) {
        (Some(_), _) => format!("{} of {} tools", matched.len(), total),
        (None, 1) => "1 tool".to_owned(),
        (None, n) => format!("{n} tools"),
    };
    let _ = writeln!(out, "{server}: {transport} server, {count}");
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
            "\n... and {} more; run mcp-{server} --grep <pattern> to narrow the list, \
             or mcp-{server} --all to print every tool",
            matched.len() - shown
        );
    }
    if let Some(pattern) = grep
        && matched.is_empty()
        && total > 0
    {
        let _ = write!(out, "\nNothing matches \"{}\".", escape_line(pattern));
        let close = close_names(pattern, tools);
        if close.is_empty() {
            let _ = writeln!(out, " Run mcp-{server} --all to list every tool.");
        } else {
            let names: Vec<_> = close.into_iter().map(escape_line).collect();
            let _ = writeln!(out, " Close names: {}", names.join(", "));
        }
    }
    // Nothing else tells the model that there are any.
    if resources > 0 && grep.is_none() {
        let these = if resources == 1 {
            "1 resource"
        } else {
            &format!("{resources} resources")
        };
        let _ = writeln!(
            out,
            "\nIt has {these} to read; run mcp-{server} --resources to list them"
        );
    }
    if with_usage {
        let _ = write!(out, "\nUsage:\n{}", usage(&format!("mcp-{server}")));
    }
    out
}

/// What a server's command takes besides nothing at all, and what each does.
const FORMS: [(&str, &str); 8] = [
    ("--all", "list every tool"),
    (
        "--grep <pattern>",
        "list tools whose name or description matches",
    ),
    (
        "--resources",
        "list what can be read, with --grep and --all too",
    ),
    ("--read <address>", "read one resource"),
    (
        "<tool> --help",
        "show a tool's description and input schema",
    ),
    ("<tool> --json '<object>'", "call a tool with a JSON object"),
    (
        "<tool> --json -",
        "call a tool with a JSON object from stdin",
    ),
    (
        "<tool> --<property> <value>",
        "call a tool with scalar properties",
    ),
];

/// One line for each form of the command called `name`.
pub(crate) fn usage(name: &str) -> String {
    let lines = FORMS.map(|(form, does)| format!("  {name} {form:<27}  {does}\n"));
    lines.concat()
}

/// The listing `mcp-<server> --resources` prints: a header, then one line per resource,
/// with the address that `--read` takes.
pub(crate) fn resource_list(
    server: &str,
    resources: &[ResourceInfo],
    narrow: Narrow<'_>,
) -> String {
    let pattern = narrow.grep.map(str::to_lowercase);
    let matched: Vec<&ResourceInfo> = resources
        .iter()
        .filter(|resource| {
            let texts = [&resource.uri, resource.label(), &resource.description];
            pattern.as_ref().is_none_or(|pattern| {
                texts
                    .iter()
                    .any(|text| text.to_lowercase().contains(pattern))
            })
        })
        .collect();
    let server = escape_line(server);
    let count = match (narrow.grep, resources.len()) {
        (Some(_), total) => format!("{} of {total} resources", matched.len()),
        (None, 1) => "1 resource".to_owned(),
        (None, total) => format!("{total} resources"),
    };
    let mut out = format!("{server}: {count}\n");
    if matched.is_empty() {
        return out;
    }
    let limit = if narrow.all {
        usize::MAX
    } else {
        LISTING_LIMIT
    };
    let lines: Vec<(&str, String)> = matched
        .iter()
        .take(limit)
        .map(|resource| {
            let said = match resource.description.trim() {
                "" => resource.label().to_owned(),
                said => format!("{}: {said}", resource.label()),
            };
            (resource.uri.as_str(), said)
        })
        .collect();
    out.push('\n');
    out.push_str(&tool_lines(
        lines.iter().map(|(uri, said)| (*uri, Some(said.as_str()))),
    ));
    if matched.iter().take(limit).any(|resource| resource.template) {
        out.push_str("\nPut a value in place of each {name} to read one of those.\n");
    }
    if matched.len() > limit {
        let _ = writeln!(
            out,
            "\n... and {} more; run mcp-{server} --resources --grep <pattern> to narrow the \
             list, or mcp-{server} --resources --all to print every one",
            matched.len() - limit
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
/// each with binary payloads elided and, for a picture, what `seen` says became of it,
/// structured content as JSON when no text was printed, and `isError` as exit code 1 with
/// the content on stderr.
pub(crate) fn result(result: &CallToolResult, seen: &[Seen]) -> Rendered {
    let mut seen = seen.iter();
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
                    let mut line = json!({
                        "type": "resource",
                        "uri": uri,
                        "mimeType": mime_type,
                        "blob": elided(blob),
                    });
                    if is_picture(mime_type.as_deref()) {
                        say_seen(&mut line, seen.next());
                    }
                    push_line(&mut body, &escape_json(&sorted(line).to_string()));
                }
                #[allow(unreachable_patterns)]
                _ => push_line(&mut body, &json_of(block)),
            },
            ContentBlock::Image(image) => {
                let mut line = json!({
                    "type": "image",
                    "mimeType": image.mime_type,
                    "data": elided(&image.data),
                });
                say_seen(&mut line, seen.next());
                push_line(&mut body, &escape_json(&sorted(line).to_string()));
            }
            ContentBlock::Audio(audio) => push_line(
                &mut body,
                &escape_json(
                    &sorted(json!({ "type": "audio", "mimeType": audio.mime_type, "data": elided(&audio.data) }))
                        .to_string(),
                ),
            ),
            other => push_line(&mut body, &json_of(other)),
        }
    }
    if !printed_text && let Some(structured) = &result.structured_content {
        let pretty = serde_json::to_string_pretty(&sorted(structured.clone()))
            .expect("a JSON value serializes");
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

/// Say on the line of a picture whether the model sees it.
fn say_seen(line: &mut serde_json::Value, seen: Option<&Seen>) {
    match seen {
        Some(Seen::Shown(number)) => line["picture"] = json!(number),
        Some(Seen::Not(why)) => line["not_shown"] = json!(why),
        None => {}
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
    format!("<{} bytes elided>", bytes_of(base64))
}

/// How many bytes a base64 payload holds.
pub(crate) fn bytes_of(base64: &str) -> usize {
    let padding = base64
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'=')
        .count();
    (base64.len() / 4 * 3).saturating_sub(padding)
}

/// A size as a person reads it, such as `6 KB`.
pub(crate) fn size_text(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KB", bytes.div_ceil(1024)),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests;
