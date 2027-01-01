//! Turning the HTML of a page into Markdown.
//!
//! What a reader does not see is left out: scripts, menus, hidden elements, and comments.

use std::collections::BTreeSet;
use std::sync::Arc;

use htmd::element_handler::{HandlerResult, Handlers};
use htmd::node::Node;
use htmd::options::{BulletListMarker, HrStyle, NestingDepthLimit, Options};
use htmd::{Element, HtmlToMarkdown};
use reqwest::Url;
use servo_agent_plugin_sdk::{display_safe, is_hidden as is_unseen};

mod cost;

/// Elements that have no text for a reader, or only the parts of a form.
const NEVER: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "math", "iframe", "object", "embed",
    "canvas", "audio", "video", "map", "dialog", "input", "select", "textarea", "progress",
    "meter", "link", "meta", "title", "head",
];
/// How deep elements are followed. A person writes a few dozen, and only a trap has more.
const DEEPEST: usize = 256;
/// With fewer letters than this, the main part of a page is taken for a mistake.
const MAIN_LEAST: usize = 200;
/// The longest address of a picture that is worth its place.
const PICTURE_LONGEST: usize = 300;

/// A page as text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Readable {
    pub(crate) title: Option<String>,
    pub(crate) text: String,
}

/// `html`, which came from `base`, as Markdown. `None` when it is built so that nobody could
/// read it in a sensible time.
pub(crate) fn from_html(html: &str, base: &Url) -> Option<Readable> {
    if !cost::is_affordable(html) {
        return None;
    }
    let tree = HtmlToMarkdown::new().html_to_tree(html).ok()?;
    let root = tree.root();
    if !cost::is_flat(&root, DEEPEST) {
        return None;
    }
    let mut tags = BTreeSet::new();
    let mut title = None;
    let mut declared = None;
    let mut mains = Vec::new();
    let mut articles = Vec::new();
    root.find(|node| {
        let Some(tag) = node.tag_name() else {
            return false;
        };
        if !tags.contains(tag) {
            tags.insert(tag.to_owned());
        }
        match tag {
            "title" if title.is_none() && !is_in(node, "svg") => {
                title = Some(one_line(&letters(node)));
            }
            "base" if declared.is_none() => {
                declared = node.attr("href").and_then(|to| base.join(&to).ok());
            }
            _ => {}
        }
        false
    });
    let is_main = |node: &Node<'_>| {
        node.tag_name() == Some("main") || node.attr("role").as_deref() == Some("main")
    };
    if let Some(main) = root.find(is_main) {
        mains.push(main);
    }
    root.find(|node| {
        if node.tag_name() == Some("article") {
            articles.push(());
        }
        articles.len() > 1
    });
    // The only article has the text, and what is around it in the main part is menus, unless
    // the heading of the page is there.
    if articles.len() == 1
        && let Some(article) = root.find(|node| node.tag_name() == Some("article"))
        && (mains.is_empty() || has_h1(&article))
    {
        mains.insert(0, article);
    }

    let base = Arc::new(declared.unwrap_or_else(|| base.clone()));
    let converter = converter(&tags, &base);
    let main = mains
        .iter()
        .filter_map(|main| converter.convert(main).ok())
        .find(|text| count_letters(text) >= MAIN_LEAST);
    let text = main.unwrap_or_else(|| converter.convert(&root).unwrap_or_default());
    Some(Readable {
        title: title.filter(|title| !title.is_empty()),
        text: tidy(&text),
    })
}

/// How many characters of `text` are not white space.
pub(crate) fn count_letters(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

/// `text` without what cannot be seen, on lines without white space at their ends. Outside a
/// code block there is never more than one empty line in a row, and none between two items of
/// a list that are one line each.
pub(crate) fn tidy(text: &str) -> String {
    let safe = display_safe(text);
    let mut out = String::with_capacity(safe.len());
    let mut fence: Option<String> = None;
    let mut empty = 0;
    let mut above = None;
    for line in safe.lines() {
        // Scripts and emoji need a joiner, and a tab or another space is seen well enough.
        let seen = |c: char| c.is_whitespace() || is_joiner(c) || !is_unseen(c);
        let line = if line.chars().all(seen) {
            line.trim_end().to_owned()
        } else {
            line.chars()
                .filter(|&c| seen(c))
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        let mark: String = line
            .trim_start()
            .chars()
            .take_while(|&c| c == '`')
            .collect();
        match &fence {
            Some(open) if mark.len() >= open.len() && line.trim() == mark => fence = None,
            None if mark.len() >= 3 => fence = Some(mark),
            _ => {}
        }
        let item = fence.is_none().then(|| item_indent(&line)).flatten();
        if item.is_some() && item == above && empty > 0 && out.ends_with("\n\n") {
            out.pop();
        }
        if line.is_empty() {
            empty += 1;
            if (empty > 1 && fence.is_none()) || out.is_empty() {
                continue;
            }
        } else {
            empty = 0;
            above = item;
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.truncate(out.trim_end().len());
    out
}

fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
}

/// How far in the item of a list starts that `line` is.
fn item_indent(line: &str) -> Option<usize> {
    let text = line.trim_start_matches(' ');
    text.starts_with("- ").then(|| line.len() - text.len())
}

fn converter(tags: &BTreeSet<String>, base: &Arc<Url>) -> HtmlToMarkdown {
    let options = Options {
        bullet_list_marker: BulletListMarker::Dash,
        ul_bullet_spacing: 1,
        ol_number_spacing: 1,
        hr_style: HrStyle::Dashes,
        pad_table_cells: false,
        nesting_depth_limit: NestingDepthLimit::Omit(DEEPEST),
        ..Options::default()
    };
    let (links, pictures) = (Arc::clone(base), Arc::clone(base));
    let mut builder = HtmlToMarkdown::builder()
        .options(options)
        .add_handler(vec!["pre"], code_block)
        .add_handler(vec!["h1", "h2", "h3", "h4", "h5", "h6"], heading)
        .add_handler(vec!["a"], move |all: &dyn Handlers, it: &Element| {
            link(all, it, &links)
        })
        .add_handler(vec!["img"], move |_: &dyn Handlers, it: &Element| {
            picture(it.node, &pictures)
        });
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    if !tags.is_empty() {
        // The last one that is added is asked first, so nothing hidden gets to another.
        builder = builder.add_handler(tags, |all: &dyn Handlers, it: &Element| {
            if is_left_out(it.node, it.tag) {
                None
            } else {
                all.fallback(it)
            }
        });
    }
    builder.build()
}

/// Whether a reader of the page would not see `node`, or it is not part of what they came for.
fn is_left_out(node: &Node<'_>, tag: &str) -> bool {
    if NEVER.contains(&tag) || is_hidden(node) {
        return true;
    }
    let role = node.attr("role");
    match tag {
        "nav" => true,
        "button" => !is_in_heading(node) && !is_in(node, "code"),
        // The source of a quotation is in one too.
        "footer" => !is_in(node, "blockquote"),
        // Documentation puts its notes in these, and a site its menus.
        "header" | "aside" => !is_in(node, "main") && !is_in(node, "article") && !has_h1(node),
        _ => matches!(role.as_deref(), Some("navigation" | "search" | "dialog")),
    }
}

fn is_hidden(node: &Node<'_>) -> bool {
    // A tab that is not chosen is one click away.
    if node.attr("role").as_deref() == Some("tabpanel") {
        return false;
    }
    let is_off = |value: &str| !value.eq_ignore_ascii_case("until-found");
    if node.attr("hidden").is_some_and(|value| is_off(&value))
        || node
            .attr("aria-hidden")
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
    {
        return true;
    }
    node.attr("style").is_some_and(|style| {
        style.split(';').any(|rule| {
            let Some((name, value)) = rule.split_once(':') else {
                return false;
            };
            let value = value.trim().to_ascii_lowercase();
            // `none ! important` and `none/**/` are `none` too.
            let value = value
                .split(['!', '/'])
                .next()
                .unwrap_or_default()
                .trim_end();
            match name.trim().to_ascii_lowercase().as_str() {
                "display" => value == "none",
                "visibility" => value == "hidden",
                "opacity" | "font-size" => {
                    let number = value.trim_end_matches(|c: char| c.is_alphabetic() || c == '%');
                    number.parse::<f32>().is_ok_and(|number| number == 0.0)
                }
                _ => false,
            }
        })
    })
}

fn above<'a>(node: &Node<'a>) -> impl Iterator<Item = Node<'a>> {
    std::iter::successors(node.parent(), Node::parent).take(DEEPEST)
}

fn is_in(node: &Node<'_>, tag: &str) -> bool {
    above(node).any(|above| above.tag_name() == Some(tag))
}

fn is_in_heading(node: &Node<'_>) -> bool {
    above(node).any(|above| {
        matches!(
            above.tag_name(),
            Some("h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "summary")
        )
    })
}

fn has_h1(node: &Node<'_>) -> bool {
    node.find(|inner| inner.tag_name() == Some("h1")).is_some()
}

/// The text in `node`, as it is written.
fn letters(node: &Node<'_>) -> String {
    let mut text = String::new();
    node.find(|inner| {
        if let Some(piece) = inner.text() {
            text.push_str(&piece);
        }
        false
    });
    text
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn heading(all: &dyn Handlers, it: &Element) -> Option<HandlerResult> {
    let inline = htmd::element_handler::Context::INLINE;
    let text = one_line(&all.walk_children_content(it.node, inline));
    if text.is_empty() {
        return None;
    }
    if it.context.is_inline() {
        return Some(text.into());
    }
    let level = it.tag[1..].parse().unwrap_or(1);
    Some(format!("\n\n{} {text}\n\n", "#".repeat(level)).into())
}

fn link(all: &dyn Handlers, it: &Element, base: &Url) -> Option<HandlerResult> {
    let content = all.walk_children_content(it.node, it.context);
    let text = content.trim();
    // A mark beside a heading that leads to the heading itself.
    if text.is_empty() || matches!(text, "#" | "\\#" | "¶" | "§" | "🔗") {
        return None;
    }
    let to = it.node.attr("href");
    let target = to
        .as_deref()
        .filter(|to| !to.trim_start().starts_with('#'))
        .and_then(|to| base.join(to.trim()).ok())
        .filter(|to| matches!(to.scheme(), "http" | "https" | "mailto"))
        .filter(|to| !is_same_page(to, base));
    let Some(target) = target else {
        return Some(content.into());
    };
    if is_in_heading(it.node) {
        return Some(content.into());
    }
    let target = destination(&target);
    if text.contains("\n\n") {
        // A whole card that is a link.
        return Some(format!("{content}\n\n<{}>\n\n", target.trim_matches(['<', '>'])).into());
    }
    let before = if content.starts_with(' ') { " " } else { "" };
    let after = if content.ends_with(' ') { " " } else { "" };
    let text = text.split('\n').map(str::trim).collect::<Vec<_>>();
    Some(format!("{before}[{}]({target}){after}", text.join(" ")).into())
}

fn is_same_page(to: &Url, base: &Url) -> bool {
    let (mut to, mut base) = (to.clone(), base.clone());
    let is_part = to.fragment().is_some();
    to.set_fragment(None);
    base.set_fragment(None);
    is_part && to == base
}

fn destination(to: &Url) -> String {
    match to.as_str() {
        to if to.contains(['(', ')']) => format!("<{to}>"),
        to => to.to_owned(),
    }
}

fn picture(node: &Node<'_>, base: &Url) -> Option<HandlerResult> {
    let about = one_line(&node.attr("alt")?);
    if about.is_empty() {
        return None;
    }
    let about = about.replace(['[', ']'], "");
    let from = node
        .attr("src")
        .and_then(|from| base.join(from.trim()).ok())
        .filter(|from| matches!(from.scheme(), "http" | "https"))
        .filter(|from| from.as_str().len() <= PICTURE_LONGEST);
    Some(match from {
        Some(from) => format!("![{about}]({})", destination(&from)).into(),
        None => about.into(),
    })
}

/// A `pre` as a fenced block, with its language.
///
/// Sites that color their code put each line in an element of its own, and some have no line
/// break there at all.
fn code_block(all: &dyn Handlers, it: &Element) -> Option<HandlerResult> {
    if it.context.is_inline() {
        return all.fallback(it);
    }
    let mut code = String::new();
    let mut has_code = false;
    // What is beside the code, such as the name of its language, is no part of it.
    for child in &it.node.children() {
        if child.tag_name() == Some("code") && !is_hidden(&child) {
            has_code = true;
            write_code(&child, &mut code, 0);
            code.push('\n');
        }
    }
    if !has_code {
        write_code(it.node, &mut code, 0);
    }
    let code = code.trim_matches('\n');
    if code.trim().is_empty() {
        return None;
    }
    let longest = code
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(3.max(longest + 1));
    let language = language(it.node).unwrap_or_default();
    Some(format!("\n\n{fence}{language}\n{code}\n{fence}\n\n").into())
}

fn write_code(node: &Node<'_>, code: &mut String, depth: usize) {
    if depth > DEEPEST {
        return;
    }
    for child in &node.children() {
        if let Some(text) = child.text() {
            code.push_str(&text);
            continue;
        }
        let Some(tag) = child.tag_name() else {
            continue;
        };
        if tag == "br" {
            code.push('\n');
            continue;
        }
        if NEVER.contains(&tag) || is_hidden(&child) || (tag == "button" && !is_code(&child)) {
            continue;
        }
        let is_line = matches!(tag, "div" | "li" | "p" | "tr");
        if is_line && !code.is_empty() && !code.ends_with('\n') {
            code.push('\n');
        }
        let before = code.len();
        write_code(&child, code, depth + 1);
        // An empty line of code is an element with nothing in it.
        if is_line && (code.len() == before || !code.ends_with('\n')) {
            code.push('\n');
        }
    }
}

/// Whether a button is a piece of the code, which it is where a site explains each name on a
/// click, and not one to copy it with.
fn is_code(button: &Node<'_>) -> bool {
    let text = letters(button).trim().to_ascii_lowercase();
    is_in(button, "code") && !text.starts_with("copy") && !text.starts_with("copied")
}

/// The language of a code block, from the names that the tools for coloring give it.
fn language(pre: &Node<'_>) -> Option<String> {
    let inner = pre.find(|node| node.tag_name() == Some("code"));
    let around = above(pre).take(2);
    std::iter::once(pre.clone())
        .chain(inner)
        .chain(around)
        .find_map(|node| {
            let said = node
                .attr("data-language")
                .or_else(|| node.attr("data-lang"));
            if let Some(said) = said {
                return Some(said.to_string());
            }
            let class = node.attr("class")?;
            class.split_whitespace().find_map(|class| {
                ["language-", "lang-", "highlight-source-", "brush:"]
                    .iter()
                    .find_map(|before| class.strip_prefix(before))
                    .map(str::to_owned)
            })
        })
        .map(|name| name.to_ascii_lowercase())
        .filter(|name| {
            (1..=20).contains(&name.len())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-#_.".contains(c))
                && !matches!(name.as_str(), "none" | "plaintext")
        })
}

#[cfg(test)]
mod tests;
