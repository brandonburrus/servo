//! The system prompt: one draft, filled in once per session.
//!
//! A5 says the prompt is built at start, resume, and `/reload`, never per turn, so
//! the same inputs must produce the same bytes: `session.created` records its
//! sha256, and a stable prompt is what makes provider-side caching work.
//!
//! Sizes are reported per contribution because the budget is a budget: when a
//! prompt grows past the warn limit, the answer to "what do I trim" has to be a
//! list, not a number.

use std::sync::Arc;

use servo_agent_sdk::PromptEnv;
use servo_agent_sdk::{Contributions, InstructionSource, PromptContribution};

/// The most tokens the base contribution may spend (tech spec, "System prompt").
///
/// A test enforces it. The base prompt is the part every session pays for, so it
/// is the one size that may not drift.
pub const BASE_PROMPT_MAX_TOKENS: u64 = 100;

/// What `budgets.system_prompt_warn_limit` defaults to.
pub const SYSTEM_PROMPT_WARN_LIMIT: u64 = 4000;

/// The id the base contribution is attributed to.
pub const CORE_BASE: &str = "core.base";

/// The id the command index is attributed to.
pub const CORE_INDEX: &str = "core.index";

/// The order the command index renders at.
///
/// A contribution below it lands between the environment block and the index, one
/// above it follows the index. The index is last among the blocks at this order, so
/// a contribution that chose 100 renders before it.
pub const INDEX_ORDER: i32 = 100;

const INTRODUCTION: &str = "You are servo, a helpful coding agent.";

const INDEX_INTRODUCTION: &str = "The commands below are installed on PATH for this session. Run `<name> --help`\n\
before first use.";

const CLOSING: &str = "When the task is complete, reply with an overview summary of what you did.";

/// The most bytes of workspace path the environment block prints, ellipsis included.
///
/// The base prompt budget is fixed while a valid checkout path is not, so the one
/// variable part is bounded: with the rest of the base at 197 bytes a 120-byte
/// path keeps the whole contribution well inside [`BASE_PROMPT_MAX_TOKENS`].
const CWD_MAX_BYTES: usize = 120;

/// The workspace path as printed in the base prompt, keeping its tail.
///
/// The end of a path is the part that names the checkout, so a path too long for
/// the budget loses its leading directories behind an ellipsis instead of the
/// directory the model is working in. Cuts land on a character boundary so a
/// non-ASCII path is never split.
fn clip_cwd(cwd: &str) -> String {
    if cwd.len() <= CWD_MAX_BYTES {
        return cwd.to_owned();
    }
    let mut start = cwd.len() - (CWD_MAX_BYTES - '…'.len_utf8());
    while !cwd.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &cwd[start..])
}

/// One line of the command index: what the command is for, in the model's terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    /// The command name, without `--help`.
    pub name: String,
    /// The one-line summary, whitespace already collapsed by the registry.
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
    sources: Vec<InstructionSource>,
    system_prompt_warn_limit: u64,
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

    /// Instruction files loaded into the prompt, in render order, without contents.
    pub fn sources(&self) -> &[InstructionSource] {
        &self.sources
    }

    /// A copy carrying different text, for a caller that must scrub secrets
    /// before the prompt is stored and hashed.
    ///
    /// The per-contribution breakdown stays as rendered, because a rewrite of
    /// the whole text cannot attribute its change to one contribution; the
    /// total and budget checks derive from the new text.
    #[must_use]
    pub fn with_text(&self, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            sizes: self.sizes.clone(),
            sources: self.sources.clone(),
            system_prompt_warn_limit: self.system_prompt_warn_limit,
        }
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

    /// The warn limit this prompt was measured against.
    pub fn system_prompt_warn_limit(&self) -> u64 {
        self.system_prompt_warn_limit
    }

    /// Whether the prompt exceeds `budgets.system_prompt_warn_limit`.
    pub fn over_system_prompt_warn_limit(&self) -> bool {
        self.total_tokens() > self.system_prompt_warn_limit
    }

    /// The largest contributions first, ties broken by id so the list is stable.
    pub fn top_contributors(&self, limit: usize) -> Vec<&Size> {
        let mut sizes: Vec<&Size> = self.sizes.iter().collect();
        sizes.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.id.cmp(&b.id)));
        sizes.into_iter().take(limit).collect()
    }

    /// The line to show a human when the prompt does not fit, or `None` when it does.
    ///
    /// Startup and `servo session inspect --system-prompt` say the same thing, so
    /// the wording lives here rather than in two callers.
    pub fn budget_warning(&self) -> Option<String> {
        if !self.over_system_prompt_warn_limit() {
            return None;
        }
        let largest = self
            .top_contributors(3)
            .iter()
            .map(|size| format!("{} {}", size.id, size.tokens))
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "system prompt is about {} tokens, over budgets.system_prompt_warn_limit of {}; largest: {largest}",
            self.total_tokens(),
            self.system_prompt_warn_limit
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

/// The base prompt, as a contribution core registers.
///
/// Being a contribution rather than a literal is what lets another plugin render
/// before it: the environment block a plugin needs above the base uses a negative
/// order, and nothing about the base changes for it.
pub(crate) fn base() -> Arc<dyn PromptContribution> {
    Arc::new(Base)
}

struct Base;

impl PromptContribution for Base {
    fn id(&self) -> &'static str {
        "base"
    }

    fn order(&self) -> i32 {
        0
    }

    fn render(&self, env: &PromptEnv) -> Option<String> {
        Some(format!(
            "{INTRODUCTION}\n\nEnvironment:\n- os: {}\n- arch: {}\n- cwd: {}\n- date: {}\n- shell: bash",
            env.os,
            env.arch,
            clip_cwd(&env.workspace_root),
            env.date
        ))
    }
}

/// One rendered block, with everything needed to place it.
struct Block {
    order: i32,
    priority: i32,
    id: String,
    text: String,
}

/// Render the prompt for `env` from the registered contributions.
///
/// Blocks render at the order they asked for, and at equal order by their plugin's
/// priority and then by registration order, with the command index after the blocks
/// that share [`INDEX_ORDER`]. The closing line always comes last: it is what the
/// model reads immediately before answering, so a plugin cannot render underneath
/// it.
///
/// `system_prompt_warn_limit` comes from config; the caller decides whether an
/// over-budget prompt is a warning or a failure. Here it only measures.
pub fn render(
    env: &PromptEnv,
    contributions: &Contributions,
    commands: &[IndexEntry],
    system_prompt_warn_limit: u64,
) -> Prompt {
    render_with(env, contributions, commands, system_prompt_warn_limit, None)
}

/// Render the prompt with `base` in place of the `core.base` block.
///
/// This is how a child session runs on a system prompt its parent chose: the base
/// is the only block replaced, so every plugin still contributes at its own order
/// and the index and the closing line are still appended. `None` renders the base
/// the plugins registered, which is what [`render`] does.
pub fn render_with(
    env: &PromptEnv,
    contributions: &Contributions,
    commands: &[IndexEntry],
    system_prompt_warn_limit: u64,
    base: Option<&str>,
) -> Prompt {
    let mut replaced = false;
    let mut sources = Vec::new();
    let mut blocks: Vec<Block> = contributions
        .prompts()
        .iter()
        .filter_map(|registered| {
            let id = format!("{}.{}", registered.plugin(), registered.contribution().id());
            // The replacement takes the place the original block would have had,
            // order and priority included: a base a caller chose renders exactly
            // where the registered one would, and the rest of the prompt is
            // arranged around it as before.
            let text = match base {
                Some(base) if id == CORE_BASE => {
                    replaced = true;
                    base.to_owned()
                }
                _ => registered
                    .contribution()
                    .render_reporting(env, &mut |source| sources.push(source))?,
            };
            Some(Block {
                order: registered.contribution().order(),
                priority: registered.priority(),
                id,
                text,
            })
        })
        .collect();
    // A plugin set without `core.base` still has to be told the base: it is the
    // one block a prompt cannot do without.
    if let Some(base) = base
        && !replaced
    {
        blocks.push(Block {
            order: 0,
            priority: i32::MIN,
            id: CORE_BASE.to_owned(),
            text: base.to_owned(),
        });
    }
    let index = index_block(commands);
    if !index.is_empty() {
        // `i32::MAX` puts the index after every block that chose its order, which is
        // what keeps the heading last without a second sort.
        blocks.push(Block {
            order: INDEX_ORDER,
            priority: i32::MAX,
            id: CORE_INDEX.to_owned(),
            text: index,
        });
    }
    // Stable, so blocks that share an order and a priority keep registration order.
    blocks.sort_by_key(|block| (block.order, block.priority));

    let mut text = String::new();
    let mut sizes: Vec<Size> = Vec::new();
    for block in &blocks {
        let separator = if text.is_empty() { 0 } else { 2 };
        if separator > 0 {
            text.push_str("\n\n");
        }
        let start = text.len();
        text.push_str(&block.text);
        // The separator belongs to the block it introduces, so every byte is
        // counted exactly once.
        push_size(&mut sizes, &block.id, text.len() - start + separator);
    }

    // Degenerate case: a set with no base block renders the closing line alone.
    let separator = if text.is_empty() { 0 } else { 2 };
    text.push_str(&"\n\n"[..separator]);
    text.push_str(CLOSING);
    push_size(&mut sizes, CORE_BASE, CLOSING.len() + separator);

    Prompt {
        text,
        sizes,
        sources,
        system_prompt_warn_limit,
    }
}

/// Add one block's bytes to its contribution's line, creating the line if this is
/// the first block that contribution rendered.
fn push_size(sizes: &mut Vec<Size>, id: &str, bytes: usize) {
    if let Some(size) = sizes.iter_mut().find(|size| size.id == id) {
        size.bytes += bytes;
        size.tokens = estimate_tokens(size.bytes);
        return;
    }
    sizes.push(Size {
        id: id.to_owned(),
        bytes,
        tokens: estimate_tokens(bytes),
    });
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
    use servo_agent_sdk::Registry;

    use super::*;

    fn env() -> PromptEnv {
        PromptEnv::new("macos", "aarch64", "/Users/u/src/repo", "2026-12-09")
    }

    /// The core base alone, which is what a build with no optional plugins has.
    fn base_only() -> Contributions {
        register("core", vec![base()])
    }

    /// Another plugin's blocks on top of the core base, the way a real build has them.
    fn with_base(other: Registry) -> Contributions {
        let mut contributions = base_only();
        contributions.add(other);
        contributions
    }

    fn registry(plugin: &str, blocks: Vec<Arc<dyn PromptContribution>>) -> Registry {
        let mut registry = Registry::new(plugin);
        for block in blocks {
            registry.prompt(block);
        }
        registry
    }

    fn register(plugin: &str, blocks: Vec<Arc<dyn PromptContribution>>) -> Contributions {
        let mut contributions = Contributions::default();
        contributions.add(registry(plugin, blocks));
        contributions
    }

    struct Stub {
        id: &'static str,
        order: i32,
        text: Option<String>,
    }

    impl Stub {
        fn text(id: &'static str, order: i32) -> Arc<dyn PromptContribution> {
            Arc::new(Self {
                id,
                order,
                text: Some(id.to_owned()),
            })
        }

        fn silent(id: &'static str, order: i32) -> Arc<dyn PromptContribution> {
            Arc::new(Self {
                id,
                order,
                text: None,
            })
        }
    }

    impl PromptContribution for Stub {
        fn id(&self) -> &'static str {
            self.id
        }

        fn order(&self) -> i32 {
            self.order
        }

        fn render(&self, _: &PromptEnv) -> Option<String> {
            self.text.clone()
        }
    }

    fn commands() -> Vec<IndexEntry> {
        vec![
            IndexEntry::new("jobs", "Run and inspect background jobs."),
            IndexEntry::new("index", "List the commands available this session."),
        ]
    }

    #[test]
    fn the_prompt_is_the_draft_filled_in() {
        let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT);
        insta::assert_snapshot!(prompt.text());
    }

    #[test]
    fn the_environment_block_lists_one_field_per_line() {
        let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT);
        assert!(
            prompt.text().contains(
                "Environment:\n- os: macos\n- arch: aarch64\n- cwd: /Users/u/src/repo\n- date: 2026-12-09\n- shell: bash"
            ),
            "{}",
            prompt.text()
        );
    }

    #[test]
    fn the_base_prompt_fits_its_budget() {
        // The workspace path is the one valid input with no natural length bound.
        let long_path = format!("/Users/someone/{}", "checkout-name/".repeat(18));
        assert!(long_path.len() > 250, "{}", long_path.len());
        let long = PromptEnv::new("macos", "aarch64", long_path, "2026-12-09");
        let prompt = render(&long, &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT);
        assert!(
            prompt.base_tokens() <= BASE_PROMPT_MAX_TOKENS,
            "base prompt is about {} tokens",
            prompt.base_tokens()
        );
        let cwd = prompt
            .text()
            .lines()
            .find_map(|line| line.strip_prefix("- cwd: "))
            .expect("the environment block names the cwd");
        assert_eq!(cwd.len(), CWD_MAX_BYTES, "{cwd}");
        assert!(cwd.starts_with('…'), "{cwd}");
        assert!(cwd.ends_with("checkout-name/"), "{cwd}");
    }

    #[test]
    fn a_long_cwd_is_cut_on_a_character_boundary() {
        let unicode = format!("/{}", "é".repeat(100));
        let cwd = clip_cwd(&unicode);
        assert!(cwd.len() <= CWD_MAX_BYTES, "{}", cwd.len());
        assert!(cwd.starts_with('…'));
    }

    #[test]
    fn no_commands_means_no_index_section_at_all() {
        let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT);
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
        let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT);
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
            let prompt = render(&env(), &base_only(), &commands, SYSTEM_PROMPT_WARN_LIMIT);
            let summed: usize = prompt.sizes().iter().map(|size| size.bytes).sum();
            assert_eq!(summed, prompt.text().len());
        }
    }

    #[test]
    fn a_contribution_below_the_index_renders_between_the_environment_and_it() {
        let contributions = with_base(registry("jobs", vec![Stub::text("status", 50)]));
        let prompt = render(
            &env(),
            &contributions,
            &commands(),
            SYSTEM_PROMPT_WARN_LIMIT,
        );
        let text = prompt.text();
        let environment = text.find("- shell: bash").expect("environment block");
        let block = text.find("\n\nstatus").expect("the contribution");
        let index = text.find("installed on PATH").expect("the index");
        assert!(environment < block && block < index, "{text}");

        let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
        assert_eq!(ids, vec![CORE_BASE, "jobs.status", CORE_INDEX]);
    }

    #[test]
    fn a_contribution_above_the_index_renders_before_the_closing_line() {
        let contributions = with_base(registry("agents_md", vec![Stub::text("root", 150)]));
        let prompt = render(
            &env(),
            &contributions,
            &commands(),
            SYSTEM_PROMPT_WARN_LIMIT,
        );
        let text = prompt.text();
        let index = text.find("installed on PATH").expect("the index");
        let block = text.find("\n\nroot").expect("the contribution");
        let closing = text.find(CLOSING).expect("the closing line");
        assert!(index < block && block < closing, "{text}");
    }

    #[test]
    fn a_contribution_that_renders_nothing_leaves_no_separator_but_keeps_its_neighbours() {
        let contributions = with_base(registry(
            "skills",
            vec![Stub::silent("none", 40), Stub::text("list", 60)],
        ));
        let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT);
        assert!(!prompt.text().contains("\n\n\n"), "{}", prompt.text());
        let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![CORE_BASE, "skills.list"],
            "a silent block costs nothing, not even a separator"
        );
    }

    #[test]
    fn priority_orders_blocks_that_chose_the_same_order() {
        let mut contributions = base_only();
        contributions.add(registry("late", vec![Stub::text("late", 50)]).with_priority(10));
        contributions.add(registry("early", vec![Stub::text("early", 50)]).with_priority(-10));
        let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT);
        let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![CORE_BASE, "early.early", "late.late"],
            "the lower priority renders first, whatever order they registered in"
        );
    }

    #[test]
    fn a_base_handed_in_replaces_the_registered_one_where_it_sat() {
        let contributions = with_base(registry("other", vec![Stub::text("block", 0)]));
        let prompt = render_with(
            &env(),
            &contributions,
            &commands(),
            SYSTEM_PROMPT_WARN_LIMIT,
            Some("You are a child agent."),
        );
        assert!(prompt.text().starts_with("You are a child agent."));
        assert!(!prompt.text().contains(INTRODUCTION));
        assert!(
            prompt.text().ends_with(CLOSING),
            "the closing line is not the caller's to replace"
        );
        let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
        assert_eq!(ids, vec![CORE_BASE, "other.block", CORE_INDEX]);
    }

    #[test]
    fn a_base_handed_in_reaches_a_set_with_no_base_block() {
        let prompt = render_with(
            &env(),
            &Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
            Some("You are a child agent."),
        );
        assert_eq!(
            prompt.text(),
            format!("You are a child agent.\n\n{CLOSING}"),
            "the base is the one block a prompt cannot do without"
        );
    }

    #[test]
    fn a_set_with_no_blocks_renders_the_closing_line_alone() {
        let prompt = render(
            &env(),
            &Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        );
        assert_eq!(prompt.text(), CLOSING);
        let sizes = prompt.sizes();
        assert_eq!(sizes.len(), 1);
        assert_eq!(sizes[0].id, CORE_BASE);
        assert_eq!(sizes[0].bytes, CLOSING.len());
    }

    #[test]
    fn two_blocks_with_one_id_share_a_budget_line() {
        let contributions = with_base(registry(
            "context",
            vec![Stub::text("meter", 20), Stub::text("meter", 30)],
        ));
        let prompt = render(&env(), &contributions, &[], SYSTEM_PROMPT_WARN_LIMIT);
        let ids: Vec<&str> = prompt.sizes().iter().map(|size| size.id.as_str()).collect();
        assert_eq!(ids, vec![CORE_BASE, "context.meter"]);
        let summed: usize = prompt.sizes().iter().map(|size| size.bytes).sum();
        assert_eq!(summed, prompt.text().len());
    }

    #[test]
    fn the_closing_line_is_attributed_to_the_base() {
        let prompt = render(&env(), &base_only(), &[], SYSTEM_PROMPT_WARN_LIMIT);
        let base = prompt
            .sizes()
            .iter()
            .find(|size| size.id == CORE_BASE)
            .expect("the base line");
        assert!(
            base.bytes > CLOSING.len(),
            "the base includes the closing line"
        );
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
        let first = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT);
        let second = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT);
        assert_eq!(first, second);
    }

    #[test]
    fn a_prompt_inside_the_budget_has_no_warning() {
        let prompt = render(&env(), &base_only(), &commands(), SYSTEM_PROMPT_WARN_LIMIT);
        assert!(!prompt.over_system_prompt_warn_limit());
        assert_eq!(prompt.budget_warning(), None);
    }

    #[test]
    fn an_over_budget_prompt_names_its_largest_contributions() {
        let prompt = render(&env(), &base_only(), &commands(), 10);
        assert!(prompt.over_system_prompt_warn_limit());
        let warning = prompt.budget_warning().expect("over budget");
        assert!(
            warning.contains("over budgets.system_prompt_warn_limit of 10")
                && warning.contains("core.base")
                && warning.contains("core.index"),
            "{warning}"
        );

        // Largest first, and the base prompt is the largest part.
        let top = prompt.top_contributors(1);
        assert_eq!(top[0].id, CORE_BASE);
    }

    /// A rendered prompt says which budget it was measured against, so a caller
    /// can print the limit it was judged by rather than the default.
    #[test]
    fn a_prompt_reports_the_budget_it_was_measured_against() {
        let prompt = render(&env(), &base_only(), &commands(), 12_345);
        assert_eq!(prompt.system_prompt_warn_limit(), 12_345);
    }
}
