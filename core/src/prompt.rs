//! The system prompt: one draft, filled in once per session.
//!
//! A5 says the prompt is built at start, resume, and `/reload`, never per turn, so
//! the same inputs must produce the same bytes: `session.created` records its
//! sha256, and a stable prompt is what makes provider-side caching work.
//!
//! Sizes are reported per contribution because the budget is a budget: when a
//! prompt grows past the soft limit, the answer to "what do I trim" has to be a
//! list, not a number.

use servo_protocol::PromptEnv;

/// The most tokens the base contribution may spend (tech spec, "System prompt").
///
/// A test enforces it. The base prompt is the part every session pays for, so it
/// is the one size that may not drift.
pub const BASE_PROMPT_MAX_TOKENS: u64 = 400;

/// What `prompt.soft_budget_tokens` defaults to.
pub const SOFT_BUDGET_TOKENS: u64 = 2000;

/// The id the base contribution is attributed to.
pub const CORE_BASE: &str = "core.base";

/// The id the command index is attributed to.
pub const CORE_INDEX: &str = "core.index";

const INTRODUCTION: &str = "You are servo, a coding agent working in the user's repository. You act by calling\n\
the `bash` tool; it is your only tool.";

/// The behavior paragraph.
///
/// The spec's draft mentions `session` here. Persistent shells arrive with the
/// shell manager, and until they do the tool schema has no `session` field, so
/// naming it would teach the model a parameter that silently does nothing.
const BEHAVIOR: &str = "Each bash call runs in a fresh process starting at the cwd. Set `timeout_s` for\n\
commands that may run long. Output that exceeds the inline limit is shortened and\n\
the full output is saved to a file whose path is shown.";

const INDEX_INTRODUCTION: &str = "The commands below are installed on PATH for this session. Run `<name> --help`\n\
before first use.";

const CLOSING: &str = "When the task is complete, reply with a short summary of what you did and anything\n\
the user should check.";

/// One line of the command index: what the command is for, in the model's terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    /// The command name, without `--help`.
    pub name: String,
    /// The one-line summary, already trimmed by the registry.
    pub summary: String,
}

impl IndexEntry {
    /// Build an entry.
    pub fn new(name: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            summary: summary.into(),
        }
    }
}

/// What one contribution cost, for the budget breakdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Size {
    /// The contribution id, e.g. `core.base`.
    pub id: String,
    /// Bytes of rendered text.
    pub bytes: usize,
    /// The estimated tokens for those bytes.
    pub tokens: u64,
}

/// A rendered system prompt and what it cost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    text: String,
    sizes: Vec<Size>,
    soft_budget_tokens: u64,
}

impl Prompt {
    /// The exact text sent as the system message.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// One entry per contribution, in render order.
    pub fn sizes(&self) -> &[Size] {
        &self.sizes
    }

    /// The estimated size of the whole prompt.
    pub fn total_tokens(&self) -> u64 {
        estimate_tokens(self.text.len())
    }

    /// The estimated size of the base contribution, the part every session pays.
    pub fn base_tokens(&self) -> u64 {
        self.sizes
            .iter()
            .find(|size| size.id == CORE_BASE)
            .map_or(0, |size| size.tokens)
    }

    /// The soft limit this prompt was measured against.
    pub fn soft_budget_tokens(&self) -> u64 {
        self.soft_budget_tokens
    }

    /// Whether the prompt is larger than the soft budget.
    pub fn over_soft_budget(&self) -> bool {
        self.total_tokens() > self.soft_budget_tokens
    }

    /// The largest contributions first, ties broken by id so the list is stable.
    pub fn top_contributors(&self, limit: usize) -> Vec<&Size> {
        let mut sizes: Vec<&Size> = self.sizes.iter().collect();
        sizes.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.id.cmp(&b.id)));
        sizes.into_iter().take(limit).collect()
    }

    /// The line to show a human when the prompt does not fit, or `None` when it does.
    ///
    /// Startup and `servo inspect --system-prompt` say the same thing, so the
    /// wording lives here rather than in two callers.
    pub fn budget_warning(&self) -> Option<String> {
        if !self.over_soft_budget() {
            return None;
        }
        let largest = self
            .top_contributors(3)
            .iter()
            .map(|size| format!("{} {}", size.id, size.tokens))
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "system prompt is about {} tokens, over the soft budget of {}; largest: {largest}",
            self.total_tokens(),
            self.soft_budget_tokens
        ))
    }
}

/// A token count from a byte count.
///
/// `bytes / 4` is the estimate the spec fixes (A9). It is not a tokenizer: the
/// budget is soft, and the number is recalibrated per provider from the usage of
/// the first response.
pub fn estimate_tokens(bytes: usize) -> u64 {
    u64::try_from(bytes / 4).unwrap_or(u64::MAX)
}

/// Render the prompt for `env` with `commands` in the index.
///
/// `soft_budget_tokens` comes from config; the caller decides whether an
/// over-budget prompt is a warning or a failure. Here it only measures.
pub fn render(env: &PromptEnv, commands: &[IndexEntry], soft_budget_tokens: u64) -> Prompt {
    let environment = format!(
        "Environment: {} {}, cwd {}, date {}, shell bash.",
        env.os, env.arch, env.workspace_root, env.date
    );

    let mut text = String::new();
    text.push_str(INTRODUCTION);
    text.push_str("\n\n");
    text.push_str(&environment);
    text.push_str("\n\n");
    text.push_str(BEHAVIOR);

    let index = index_block(commands);
    let index_region = if index.is_empty() {
        0
    } else {
        text.push_str("\n\n");
        text.push_str(&index);
        index.len() + 2
    };

    text.push_str("\n\n");
    text.push_str(CLOSING);

    let base_bytes = text.len() - index_region;
    let mut sizes = vec![Size {
        id: CORE_BASE.to_owned(),
        bytes: base_bytes,
        tokens: estimate_tokens(base_bytes),
    }];
    if index_region > 0 {
        sizes.push(Size {
            id: CORE_INDEX.to_owned(),
            bytes: index_region,
            tokens: estimate_tokens(index_region),
        });
    }

    Prompt {
        text,
        sizes,
        soft_budget_tokens,
    }
}

/// The index section, or an empty string when there are no commands.
///
/// An index with no entries would leave the model reading a heading about commands
/// that are not there, so the whole section goes, not just the lines.
fn index_block(commands: &[IndexEntry]) -> String {
    if commands.is_empty() {
        return String::new();
    }
    let lines = commands
        .iter()
        .map(|entry| format!("- {}: {}", entry.name, entry.summary))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{INDEX_INTRODUCTION}\n\n{lines}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> PromptEnv {
        PromptEnv::new("macos", "aarch64", "/Users/u/src/repo", "2026-12-09")
    }

    fn commands() -> Vec<IndexEntry> {
        vec![
            IndexEntry::new("jobs", "Run and inspect background jobs."),
            IndexEntry::new("index", "List the commands available this session."),
        ]
    }

    #[test]
    fn the_prompt_is_the_draft_filled_in() {
        let prompt = render(&env(), &[], SOFT_BUDGET_TOKENS);
        insta::assert_snapshot!(prompt.text());
    }

    #[test]
    fn the_environment_line_states_what_the_base_prompt_promised() {
        let prompt = render(&env(), &[], SOFT_BUDGET_TOKENS);
        assert!(
            prompt.text().contains(
                "Environment: macos aarch64, cwd /Users/u/src/repo, date 2026-12-09, shell bash."
            ),
            "{}",
            prompt.text()
        );
    }

    #[test]
    fn the_base_prompt_fits_its_budget() {
        // A deep checkout is the realistic worst case for the one variable part.
        let long = PromptEnv::new(
            "macos",
            "aarch64",
            "/Users/someone/conductor/repos/very-long-checkout-name",
            "2026-12-09",
        );
        let prompt = render(&long, &[], SOFT_BUDGET_TOKENS);
        assert!(
            prompt.base_tokens() <= BASE_PROMPT_MAX_TOKENS,
            "base prompt is about {} tokens",
            prompt.base_tokens()
        );
    }

    #[test]
    fn no_commands_means_no_index_section_at_all() {
        let prompt = render(&env(), &[], SOFT_BUDGET_TOKENS);
        assert!(
            !prompt.text().contains("installed on PATH"),
            "{}",
            prompt.text()
        );
        assert_eq!(
            prompt
                .sizes()
                .iter()
                .map(|size| size.id.as_str())
                .collect::<Vec<_>>(),
            vec![CORE_BASE]
        );
    }

    #[test]
    fn the_index_lists_one_line_per_command_in_order() {
        let prompt = render(&env(), &commands(), SOFT_BUDGET_TOKENS);
        assert!(
            prompt.text().contains(
                "The commands below are installed on PATH for this session. Run `<name> --help`\n\
                 before first use.\n\n\
                 - jobs: Run and inspect background jobs.\n\
                 - index: List the commands available this session."
            ),
            "{}",
            prompt.text()
        );
        assert_eq!(
            prompt
                .sizes()
                .iter()
                .map(|size| size.id.as_str())
                .collect::<Vec<_>>(),
            vec![CORE_BASE, CORE_INDEX]
        );
    }

    #[test]
    fn the_sizes_account_for_every_byte() {
        for commands in [Vec::new(), commands()] {
            let prompt = render(&env(), &commands, SOFT_BUDGET_TOKENS);
            let summed: usize = prompt.sizes().iter().map(|size| size.bytes).sum();
            assert_eq!(summed, prompt.text().len());
        }
    }

    #[test]
    fn a_token_is_four_bytes() {
        assert_eq!(estimate_tokens(0), 0);
        assert_eq!(estimate_tokens(4), 1);
        assert_eq!(estimate_tokens(7), 1);
        assert_eq!(estimate_tokens(4096), 1024);
    }

    #[test]
    fn the_same_inputs_render_the_same_bytes() {
        let first = render(&env(), &commands(), SOFT_BUDGET_TOKENS);
        let second = render(&env(), &commands(), SOFT_BUDGET_TOKENS);
        assert_eq!(first, second);
    }

    #[test]
    fn a_prompt_inside_the_budget_has_no_warning() {
        let prompt = render(&env(), &commands(), SOFT_BUDGET_TOKENS);
        assert!(!prompt.over_soft_budget());
        assert_eq!(prompt.budget_warning(), None);
    }

    #[test]
    fn an_over_budget_prompt_names_its_largest_contributions() {
        let prompt = render(&env(), &commands(), 10);
        assert!(prompt.over_soft_budget());
        let warning = prompt.budget_warning().expect("over budget");
        assert!(
            warning.contains("over the soft budget of 10")
                && warning.contains("core.base")
                && warning.contains("core.index"),
            "{warning}"
        );

        // Largest first, and the base prompt is the largest part.
        let top = prompt.top_contributors(1);
        assert_eq!(top[0].id, CORE_BASE);
    }
}
