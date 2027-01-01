//! Sizing what the summarizer is given to the window it has.

use servo_agent_plugin_sdk::ContextInfo;

/// How many bytes the summarizer is given for each token of its window: half the
/// window at four bytes a token, which leaves the other half for the
/// instructions, the answer, and what the estimate gets wrong.
const INPUT_BYTES_PER_WINDOW_TOKEN: usize = 2;

/// The least the summarizer is given, whatever window is declared. A window that
/// small is no real model's, and cutting to it would replace messages the
/// summarizer never read.
const MIN_INPUT_BYTES: usize = 8 * 1024;

/// How much the summarizer may be given, or `None` when its window is unknown.
pub(crate) fn summarizer_budget(info: &ContextInfo) -> Option<usize> {
    info.summarizer_limit.map(|window| {
        usize::try_from(window)
            .unwrap_or(usize::MAX)
            .saturating_mul(INPUT_BYTES_PER_WINDOW_TOKEN)
            .max(MIN_INPUT_BYTES)
    })
}

/// `text` held to `budget` bytes by leaving out its middle.
pub(crate) fn fitted(text: String, budget: Option<usize>) -> String {
    let Some(budget) = budget.filter(|budget| text.len() > *budget) else {
        return text;
    };
    // Room for the line that says what is missing.
    let kept = budget.saturating_sub(96) / 2;
    let head = text.floor_char_boundary(kept);
    let tail = text.ceil_char_boundary(text.len() - kept);
    format!(
        "{}\n[... {} bytes left out to fit the summarizer's window ...]\n{}",
        &text[..head],
        tail - head,
        &text[tail..]
    )
}

#[cfg(test)]
mod tests;
