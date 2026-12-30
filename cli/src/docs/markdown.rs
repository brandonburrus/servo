//! A docs page as plain Markdown, its MDX components written as what they show.
//!
//! The site does the same for its `.md` pages in `docs/src/lib/plain-markdown.ts`,
//! and the case in `testing/docs-markdown/` holds the two to each other.

/// One page: what its frontmatter says, and its body as Markdown.
pub(super) struct Page {
    pub(super) title: String,
    description: String,
    /// Where the page comes in its group, lowest first.
    pub(super) order: u32,
    /// Left out of listings, and still there to read by name.
    pub(super) hidden: bool,
    body: String,
}

impl Page {
    /// Read a page from its MDX source.
    pub(super) fn parse(source: &str) -> Self {
        let (head, body) = source
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
            .unwrap_or(("", source));
        let field = |name: &str| {
            head.lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
                .map(|value| unquoted(value.trim()))
        };
        let tokens = tokens(body);
        let (body, _) = render(&mut tokens.into_iter(), None);
        Self {
            title: field("title").unwrap_or_default(),
            description: field("description").unwrap_or_default(),
            order: field("order").and_then(|n| n.parse().ok()).unwrap_or(100),
            hidden: field("hidden").is_some_and(|value| value == "true"),
            body: tidy(&body),
        }
    }

    /// The whole page, as `servo docs <page>` prints it.
    pub(super) fn text(&self) -> String {
        format!(
            "# {}\n\n{}\n\n{}\n",
            self.title, self.description, self.body
        )
    }
}

fn unquoted(value: &str) -> String {
    if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        inner.replace("''", "'")
    } else {
        value.to_owned()
    }
}

enum Token<'a> {
    Text(&'a str),
    Open {
        name: &'a str,
        attrs: Vec<(&'a str, &'a str)>,
        closed: bool,
    },
    Close(&'a str),
}

/// The body split at its component tags, with code left alone and JSX comments
/// dropped.
fn tokens(body: &str) -> Vec<Token<'_>> {
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let (mut at, mut from) = (0, 0);
    while at < bytes.len() {
        if (at == 0 || bytes[at - 1] == b'\n')
            && let Some(end) = fence_end(body, at)
        {
            at = end;
            continue;
        }
        match bytes[at] {
            b'`' => at = span_end(bytes, at),
            b'{' if body[at..].starts_with("{/*") => {
                out.push(Token::Text(&body[from..at]));
                at = body[at..]
                    .find("*/}")
                    .map_or(body.len(), |end| at + end + 3);
                from = at;
            }
            b'<' => match tag(&body[at..]) {
                Some((token, length)) => {
                    // The indentation before a tag belongs to the markup, not to
                    // the page: four spaces of it would read as a code block.
                    let text = &body[from..at];
                    let trimmed = text.trim_end_matches([' ', '\t']);
                    let kept = if trimmed.is_empty() || trimmed.ends_with('\n') {
                        trimmed
                    } else {
                        text
                    };
                    out.push(Token::Text(kept));
                    out.push(token);
                    at += length;
                    from = at;
                }
                None => at += 1,
            },
            _ => at += 1,
        }
    }
    out.push(Token::Text(&body[from..]));
    out
}

/// The marker a line opens or closes a fenced block with.
fn fence(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let first = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = line.len() - line.trim_start_matches(first).len();
    (length >= 3).then(|| &line[..length])
}

/// Where the fenced block opening at `at` ends, when one opens there.
fn fence_end(body: &str, at: usize) -> Option<usize> {
    let mut lines = body[at..].split_inclusive('\n');
    let first = lines.next()?;
    let marker = fence(first)?;
    let mut end = at + first.len();
    for line in lines {
        end += line.len();
        let closing = line.trim();
        if closing.starts_with(marker) && closing.chars().all(|c| marker.starts_with(c)) {
            break;
        }
    }
    Some(end)
}

/// Where the inline code starting at `at` ends, or past its backticks when
/// nothing closes it.
fn span_end(bytes: &[u8], at: usize) -> usize {
    let run = |from: usize| bytes[from..].iter().take_while(|&&b| b == b'`').count();
    let opening = run(at);
    let mut next = at + opening;
    while next < bytes.len() {
        if bytes[next] == b'`' {
            let length = run(next);
            next += length;
            if length == opening {
                return next;
            }
        } else {
            next += 1;
        }
    }
    at + opening
}

/// The component tag `text` starts with, and how long it is. A component's name is
/// capitalized; anything else after `<` is prose.
fn tag(text: &str) -> Option<(Token<'_>, usize)> {
    let closing = text.starts_with("</");
    let mut rest = &text[if closing { 2 } else { 1 }..];
    if !rest.starts_with(|c: char| c.is_ascii_uppercase()) {
        return None;
    }
    let name = word(&mut rest);
    let used = |rest: &str| text.len() - rest.len();
    if closing {
        let rest = rest.trim_start().strip_prefix('>')?;
        return Some((Token::Close(name), used(rest)));
    }
    let mut attrs = Vec::new();
    loop {
        rest = rest.trim_start();
        let closed = rest.starts_with("/>");
        if closed || rest.starts_with('>') {
            let rest = &rest[if closed { 2 } else { 1 }..];
            let token = Token::Open {
                name,
                attrs,
                closed,
            };
            return Some((token, used(rest)));
        }
        let key = word(&mut rest);
        if key.is_empty() {
            return None;
        }
        let mut value = "";
        if let Some(after) = rest.trim_start().strip_prefix('=') {
            rest = after.trim_start();
            value = attribute(&mut rest)?;
        }
        attrs.push((key, value));
    }
}

fn word<'a>(rest: &mut &'a str) -> &'a str {
    let length = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(rest.len());
    let (word, after) = rest.split_at(length);
    *rest = after;
    word
}

/// A quoted or braced attribute value, without what encloses it.
fn attribute<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let open = rest.chars().next()?;
    let end = match open {
        '"' | '\'' => rest[1..].find(open)? + 1,
        '{' => {
            let mut depth = 0_u32;
            rest.char_indices().find_map(|(at, c)| {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(at)
            })?
        }
        _ => return None,
    };
    let value = &rest[1..end];
    *rest = &rest[end + 1..];
    Some(value)
}

/// The rendered text up to the tag closing `inside`, and each element in it on its
/// own.
fn render(
    tokens: &mut std::vec::IntoIter<Token<'_>>,
    inside: Option<&str>,
) -> (String, Vec<String>) {
    let (mut whole, mut elements) = (String::new(), Vec::new());
    while let Some(token) = tokens.next() {
        match token {
            Token::Text(text) => whole.push_str(text),
            Token::Close(name) if inside == Some(name) => break,
            Token::Close(_) => {}
            Token::Open {
                name,
                attrs,
                closed,
            } => {
                let (inner, children) = if closed {
                    Default::default()
                } else {
                    render(tokens, Some(name))
                };
                let element = component(name, &attrs, &dedent(&inner), &children);
                match name {
                    // Inline, or one entry of a tree its parent joins.
                    "Kbd" | "File" | "Folder" => whole.push_str(&element),
                    _ => {
                        whole.push_str("\n\n");
                        whole.push_str(&element);
                        whole.push_str("\n\n");
                    }
                }
                elements.push(element);
            }
        }
    }
    (whole, elements)
}

/// What one component shows, as Markdown.
fn component(name: &str, attrs: &[(&str, &str)], inner: &str, children: &[String]) -> String {
    let attr = |key: &str| {
        attrs
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
            .filter(|value| !value.is_empty())
    };
    let named = |suffix: &str| {
        let name = attr("name").unwrap_or_default();
        match attr("note") {
            Some(note) => format!("{name}{suffix}  ({note})"),
            None => format!("{name}{suffix}"),
        }
    };
    let blocks = |parts: &[Option<&str>]| {
        parts
            .iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    match name {
        "Blocks" | "Steps" | "TuiOutput" => inner.to_owned(),
        "Block" => {
            let title = attr("title").map(|title| format!("**{title}**"));
            blocks(&[title.as_deref(), Some(inner)])
        }
        "Callout" => {
            let label = attr("label").unwrap_or(match attr("type") {
                Some("tip") => "Tip",
                Some("warning") => "Warning",
                Some("archived") => "Archived",
                _ => "Note",
            });
            prefixed(&format!("**{label}**\n\n{inner}"), "> ")
        }
        "Prompt" => format!(
            "{}:\n\n```text\n{inner}\n```",
            attr("label").unwrap_or("Prompt")
        ),
        "Kbd" => attr("keys").unwrap_or(inner).to_owned(),
        "FileTree" => {
            let entries = children.join("\n");
            let tree = match attr("title") {
                Some(title) => format!("{title}/\n{}", prefixed(&entries, "  ")),
                None => entries,
            };
            format!("```text\n{tree}\n```")
        }
        "Folder" if children.is_empty() => named("/"),
        "Folder" => format!("{}\n{}", named("/"), prefixed(&children.join("\n"), "  ")),
        "File" => named(""),
        "TuiMock" => {
            // What is typed at the prompt is often the whole of the example.
            let prompt = attr("prompt").map(|prompt| format!("**Prompt:** {prompt}"));
            blocks(&[
                attr("label"),
                Some(inner),
                prompt.as_deref(),
                attr("caption"),
            ])
        }
        "Video" => format!(
            "Video: [{}](https://getservo.dev/videos/{}-light.mp4) ({})",
            attr("title").unwrap_or_default(),
            attr("name").unwrap_or_default(),
            attr("length").unwrap_or_default()
        ),
        "TuiTurn" => format!("**You:** {inner}"),
        "TuiReply" => format!("**Servo:** {inner}"),
        "TuiCommand" => {
            let status = attr("status").filter(|status| *status != "ok");
            let ended: Vec<&str> = status.into_iter().chain(attr("result")).collect();
            let mut line = format!("**Command:** {}", attr("description").unwrap_or_default());
            if !ended.is_empty() {
                line.push_str(&format!(" ({})", ended.join(", ")));
            }
            if let Some(command) = attr("command") {
                line.push_str(&format!("\n\n```bash\n{command}\n```"));
            }
            blocks(&[Some(&line), Some(inner)])
        }
        // Left in sight, so the test that no tag survives names it.
        _ => format!("<{name}>{inner}</{name}>"),
    }
}

/// Each line behind `prefix`, an empty one without its trailing space.
fn prefixed(text: &str, prefix: &str) -> String {
    text.lines()
        .map(|line| match line {
            "" => prefix.trim_end().to_owned(),
            line => format!("{prefix}{line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each line of `text` with whether it is part of a fenced block's content.
fn lines_in_fences(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut open: Option<&str> = None;
    text.lines().map(move |line| match open {
        Some(marker) => {
            let closing = line.trim();
            if closing.starts_with(marker) && closing.chars().all(|c| marker.starts_with(c)) {
                open = None;
                (line, false)
            } else {
                (line, true)
            }
        }
        None => {
            open = fence(line);
            (line, false)
        }
    })
}

/// `text` without the indentation its component gave it, or the blank lines
/// around it.
fn dedent(text: &str) -> String {
    let indent = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let common = lines_in_fences(text)
        .filter(|(line, fenced)| !fenced && !line.trim().is_empty())
        .map(|(line, _)| indent(line))
        .min()
        .unwrap_or(0);
    let lines: Vec<&str> = text
        .lines()
        .map(|line| &line[common.min(indent(line))..])
        .collect();
    lines.join("\n").trim_matches('\n').trim_end().to_owned()
}

/// Outside fenced blocks, blank lines are emptied and no two follow each other.
fn tidy(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for (line, fenced) in lines_in_fences(text) {
        if fenced || !line.trim().is_empty() {
            kept.push(line);
        } else if kept.last().is_some_and(|last| !last.is_empty()) {
            kept.push("");
        }
    }
    kept.join("\n").trim_end().to_owned()
}
