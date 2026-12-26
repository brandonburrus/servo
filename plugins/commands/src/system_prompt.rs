use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    FrontendServices, Page, PagePart, PromptReport, PromptSection, PromptSize, Result,
    SessionHandle, SlashCommand,
};

/// `/system-prompt`: the prompt the model reads, and what each part of it costs.
pub(super) struct SystemPrompt;

#[async_trait]
impl SlashCommand for SystemPrompt {
    fn name(&self) -> &str {
        "system-prompt"
    }

    fn summary(&self) -> &str {
        "Show the system prompt the model reads and what each part costs"
    }

    fn details(&self) -> &str {
        "Opens a page with the estimated size of each contribution and of the tool schema, then the exact prompt, command index included. It is the prompt the next request carries: `/reload` rebuilds it, and `servo session inspect request` shows what an earlier request sent. It is read-only, takes no arguments, and does not interrupt a running turn."
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let report = session.system_prompt().await?;
        services
            .page(Page::parts("System prompt", prompt_page(&report)))
            .await
    }
}

/// What the page `/system-prompt` opens says: how big the prompt is and where the
/// size comes from, then, between two lines, the prompt as the model reads it with
/// each contribution's block named.
fn prompt_page(report: &PromptReport) -> Vec<PagePart> {
    let mut text = format!(
        "Prompt  ~{} tokens · base ~{} of {} · warning limit {}\n",
        report.total_tokens,
        report.base_tokens,
        report.base_budget_tokens,
        report.system_prompt_warn_limit
    );
    if let Some(warning) = &report.warning {
        let _ = writeln!(text, "Warning: {}", plain_feedback(warning));
        if let Some(hint) = &report.warning_hint {
            let _ = writeln!(text, "Hint: {}", plain_feedback(hint));
        }
    }
    // One column for both tables, so a tool's size sits under a contribution's.
    let width = report
        .contributions
        .iter()
        .chain(&report.tools)
        .map(|part| part.id.chars().count())
        .max()
        .unwrap_or(0)
        .max(12);
    text.push_str("\nContributions\n");
    sizes(&mut text, &report.contributions, width);
    text.push_str("\nTools\n");
    match report.tools.is_empty() {
        true => text.push_str("  None: this session sends the prompt alone\n"),
        false => sizes(&mut text, &report.tools, width),
    }
    text.push_str("\nThe prompt, exactly as the model reads it");
    let mut parts = vec![PagePart::Note { text }, PagePart::Rule];
    parts.extend(
        pieces(&report.text, &report.sections)
            .into_iter()
            .map(|(id, text)| PagePart::Text {
                text: text.to_owned(),
                marker: id.map(|id| format!("[{id}]")),
            }),
    );
    parts.push(PagePart::Rule);
    parts
}

/// `text` cut before each of `sections`, each piece with the id of its section:
/// one under the other they are the lines of `text` again. Sections that do not
/// each begin a line of it, in order, name nothing. `servo session inspect` has
/// its own copy, because this crate depends on the SDK alone.
pub(super) fn pieces<'a>(
    text: &'a str,
    sections: &'a [PromptSection],
) -> Vec<(Option<&'a str>, &'a str)> {
    let whole = vec![(None, text)];
    let mut pieces = Vec::with_capacity(sections.len() + 1);
    let (mut from, mut id) = (0, None);
    for section in sections {
        if section.start > from || id.is_some() {
            let before = text.get(from..section.start);
            let Some(before) = before.and_then(|piece| piece.strip_suffix('\n')) else {
                return whole;
            };
            pieces.push((id, before));
        }
        (from, id) = (section.start, Some(section.id.as_str()));
    }
    let Some(rest) = text.get(from..) else {
        return whole;
    };
    pieces.push((id, rest));
    pieces
}

/// One line per part, its name at the left in `width` cells and what it costs in
/// columns.
fn sizes(text: &mut String, parts: &[PromptSize], width: usize) {
    for part in parts {
        let _ = writeln!(
            text,
            "  {:<width$}  {:>7} B  {:>8} tok",
            part.id,
            part.bytes,
            format!("~{}", part.tokens)
        );
    }
}

/// Text a page draws as it is given: no terminal controls, and no Markdown code marks
/// shown as punctuation.
fn plain_feedback(text: &str) -> String {
    let safe = servo_agent_sdk::display_safe(text);
    safe.replace('`', "")
}

#[cfg(test)]
mod tests;
