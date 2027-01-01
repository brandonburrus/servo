//! Code that a plugin knows and colors itself, such as a workflow.

use std::sync::{Arc, OnceLock};

use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::{Snippet, SnippetInk, SnippetReader, SnippetSpan};

use crate::markdown::Chrome;

/// What the build registered. It goes by a text alone, so it is the same for all that is
/// drawn, as the languages are.
static READERS: OnceLock<Vec<Arc<dyn SnippetReader>>> = OnceLock::new();

pub(crate) fn install(readers: Vec<Arc<dyn SnippetReader>>) {
    let _ = READERS.set(readers);
}

/// `text` as the plugin that knows it has it, when its lines are still `lines`.
pub(crate) fn read(text: &str, lines: &[String]) -> Option<Snippet> {
    let mut readers = READERS.get()?.iter();
    let snippet = readers.find_map(|reader| reader.read(text))?;
    let says = |(spans, line): (&Vec<SnippetSpan>, &String)| {
        let mut rest = line.as_str();
        let mut spans = spans.iter();
        spans.all(|span| {
            let after = rest.strip_prefix(span.text.as_str());
            rest = after.unwrap_or(rest);
            after.is_some()
        }) && rest.is_empty()
    };
    let is_whole = snippet.lines.len() == lines.len();
    (is_whole && snippet.lines.iter().zip(lines).all(says)).then_some(snippet)
}

/// How what `tone` names is drawn.
pub(crate) fn named(tone: Role, chrome: Chrome) -> Style {
    match tone {
        Role::Workflow => chrome.workflow,
        _ => chrome.steer,
    }
}

pub(crate) fn spans(line: &[SnippetSpan], tone: Role, chrome: Chrome) -> Vec<Span<'static>> {
    let drawn = line.iter().map(|span| {
        let style = match span.ink {
            SnippetInk::Mark => chrome.dim,
            SnippetInk::Code(group) => {
                let style = chrome.code[group as usize];
                match group.italic() {
                    true => style.add_modifier(Modifier::ITALIC),
                    false => style,
                }
            }
            SnippetInk::Part => chrome.steer.add_modifier(Modifier::BOLD),
            SnippetInk::Name => named(tone, chrome).add_modifier(Modifier::BOLD),
            _ => Style::new(),
        };
        Span::styled(span.text.clone(), style)
    });
    drawn.collect()
}

#[cfg(test)]
pub(crate) mod testing {
    use servo_agent_plugin_sdk::Code;

    use super::*;

    /// Knows a text that begins with `plan `, and has the word after it as its name.
    struct Plan;

    impl SnippetReader for Plan {
        fn read(&self, text: &str) -> Option<Snippet> {
            let name = text.lines().next()?.strip_prefix("plan ")?;
            let mut lines = vec![vec![
                SnippetSpan::new("plan ", SnippetInk::Code(Code::Keyword)),
                SnippetSpan::new(name, SnippetInk::Name),
            ]];
            let rest = text.lines().skip(1).filter(|line| *line != "lost");
            lines.extend(rest.map(|line| vec![SnippetSpan::new(line, SnippetInk::Part)]));
            Some(Snippet::new("workflow", Role::Workflow, lines))
        }
    }

    pub(crate) fn know_plans() {
        install(vec![Arc::new(Plan)]);
    }
}
