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

use async_trait::async_trait;
use changes::Piece;
use servo_agent_sdk::PromptEnv;

use crate::child::Reach;
use servo_agent_sdk::{
    Contributions, InstructionSource, PromptBlock, PromptContribution, PromptEntry, PromptLayout,
    PromptSection,
};

pub(crate) mod changes;

/// The most tokens the base contribution may spend (tech spec, "System prompt").
///
/// A test enforces it. The base prompt is the part every session pays for, so it
/// is the one size that may not drift.
pub const BASE_PROMPT_MAX_TOKENS: u64 = 150;

/// What `budgets.system_prompt_warn_limit` defaults to.
pub const SYSTEM_PROMPT_WARN_LIMIT: u64 = 10000;

/// What a person can do about a prompt over `budgets.system_prompt_warn_limit`.
pub const SYSTEM_PROMPT_WARN_HINT: &str = "lower budgets.system_prompt_warn_limit or reduce the size of the prompt contributors, then restart servo";

/// The id the base contribution is attributed to.
pub const CORE_BASE: &str = "core.base";

/// The id of the block that says where a session works.
pub const CORE_ENVIRONMENT: &str = "core.environment";

/// The id the command index is attributed to.
pub const CORE_INDEX: &str = "core.index";

/// The id that the user's own `session.output_instructions` is attributed to.
const CORE_OUTPUT_INSTRUCTIONS: &str = "core.output_instructions";

/// The order the command index renders at.
///
/// A contribution below it lands between the environment block and the index, one
/// above it follows the index. The index is last among the blocks at this order, so
/// a contribution that chose 100 renders before it.
pub const INDEX_ORDER: i32 = 100;

const INTRODUCTION: &str = "You are servo, a helpful coding agent.";

/// How to work. The rest of what a model does is left to the model.
const HABITS: &str = "Keep going until the task is done, and check your work by running it. Do what was \
asked and no more.";

/// How a session ends, which a step of a workflow is told otherwise.
const SUMMARY: &str =
    " In your last message, say what changed and name anything you could not finish or check.";

const INDEX_INTRODUCTION: &str = "The commands below are installed on PATH for this session. Run them with the `bash` tool,\n\
and run `<name> --help` before first use.";

/// The same where there is no shell behind the `bash` tool.
const WITHOUT_SHELL_INTRODUCTION: &str = "Run these commands with the `bash` tool, and run `<name> --help` before first use. There is no\n\
shell, so each call is one command with every word written out: no pipe, redirect, variable, or\n\
second command. Put text in single quotes. Give long text as a here-document with a quoted end,\n\
such as <<'END', where a command reads standard input.";

const CLOSING: &str = "Prefer plain language (ISO 24495-1:2023) in GFM markdown, with mermaid diagrams \
where they help. Mermaid is rendered automatically.";

/// The most bytes of workspace path the environment block prints, ellipsis included.
///
/// The base prompt budget is fixed while a valid checkout path is not, so the one
/// variable part is bounded: with the rest of the base at about 405 bytes a 120-byte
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

/// Where a prompt is from, which decides what is known of it beside its text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Origin {
    /// Rendered here, with what it says part by part but for the base.
    Rendered {
        pieces: Vec<Piece>,
        /// How many sections stand before the command index, or would if there was one.
        index_at: usize,
    },
    /// Read back from a log, with its sections.
    Recorded,
    /// A text that somebody else rendered, with the bytes of it that they said to share.
    Foreign { shared: Option<usize> },
}

/// A rendered system prompt and what it cost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    text: String,
    sizes: Vec<Size>,
    /// Empty where no range in the text can be trusted.
    sections: Vec<PromptSection>,
    sources: Vec<InstructionSource>,
    /// The directory it names as the one to work in.
    cwd: String,
    origin: Origin,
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

    /// Where each block stands in [`text`](Self::text), in order, without the
    /// blank lines that join them.
    pub fn sections(&self) -> &[PromptSection] {
        &self.sections
    }

    /// Instruction files loaded into the prompt, in render order, without contents.
    pub fn sources(&self) -> &[InstructionSource] {
        &self.sources
    }

    /// How many bytes of [`text`](Self::text) come before what is only so in its folder. A
    /// provider that caches where it is told to is asked to cache them on their own.
    pub fn shared(&self) -> Option<usize> {
        match self.origin {
            Origin::Foreign { shared } => shared,
            Origin::Rendered { .. } | Origin::Recorded => shared_bytes(&self.sections),
        }
    }

    /// The prompt with the text and the [`shared`](Self::shared) part of the one that the
    /// session `text` was copied from sent. A `layout` that does not fit the text shares
    /// nothing.
    #[must_use]
    pub fn copied(&self, text: impl Into<String>, layout: Option<&PromptLayout>) -> Self {
        let text = text.into();
        let shared = layout
            .filter(|layout| fits(&layout.sections, &text))
            .and_then(|layout| shared_bytes(&layout.sections));
        Self {
            origin: Origin::Foreign { shared },
            ..self.with_text(text)
        }
    }

    /// What it says part by part, where that is known.
    pub(crate) fn pieces(&self) -> Option<&[Piece]> {
        match &self.origin {
            Origin::Rendered { pieces, .. } => Some(pieces),
            Origin::Recorded | Origin::Foreign { .. } => None,
        }
    }

    /// The directory it names as the one to work in.
    pub(crate) fn cwd(&self) -> &str {
        &self.cwd
    }

    /// What a log keeps of it beside its text, where its parts are known.
    pub(crate) fn layout(&self) -> Option<PromptLayout> {
        let parts = self.pieces()?.iter().map(Piece::part).collect();
        Some(PromptLayout::new(&self.cwd, self.sections.clone(), parts))
    }

    /// The prompt a log kept as `text` and `layout`, measured against the limit of this
    /// one. The files it was loaded from are not in the log. `None` where the layout is not
    /// that of the text, as after a file of the session was damaged.
    pub(crate) fn recorded(&self, text: String, layout: &PromptLayout) -> Option<Self> {
        if !fits(&layout.sections, &text) {
            return None;
        }
        let mut sizes = Vec::new();
        let mut end = 0;
        for section in &layout.sections {
            push_size(&mut sizes, &section.id, section.end.saturating_sub(end));
            end = section.end;
        }
        Some(Self {
            text,
            sizes,
            sections: layout.sections.clone(),
            sources: Vec::new(),
            cwd: layout.cwd.clone(),
            origin: Origin::Recorded,
            system_prompt_warn_limit: self.system_prompt_warn_limit,
        })
    }

    /// Name `command` in the index, last, or no longer. Nothing changes when it is as said.
    pub(crate) fn lists(&mut self, command: &IndexEntry, is_there: bool) {
        let Origin::Rendered { pieces, .. } = &mut self.origin else {
            return;
        };
        let line = index_entry(command);
        let is_it = |piece: &Piece| {
            piece.block == CORE_INDEX && piece.kind.is_some() && piece.name == line.name
        };
        if pieces.iter().any(is_it) == is_there {
            return;
        }
        if is_there {
            let last = pieces.iter().rposition(|it| it.block == CORE_INDEX);
            let at = last.map_or(pieces.len(), |at| at + 1);
            pieces.insert(at, piece_of(CORE_INDEX, &line));
        } else {
            pieces.retain(|piece| !is_it(piece));
        }
        let lines: Vec<&str> = pieces
            .iter()
            .filter(|piece| piece.block == CORE_INDEX && piece.kind.is_some())
            .map(|piece| piece.text.as_str())
            .collect();
        let index = index_text(&lines);
        // The block is told apart by its lines, so one that comes or goes with them is no
        // piece of news beside them.
        let whole = pieces
            .iter_mut()
            .find(|piece| piece.block == CORE_INDEX && piece.kind.is_none());
        if let Some(whole) = whole {
            whole.text.clone_from(&index);
        }
        self.place_index(&index);
    }

    /// Put `index` in the place of the command index, with the blank line that joins it to
    /// what is before it. An empty one takes the block out.
    fn place_index(&mut self, index: &str) {
        let Origin::Rendered { index_at, .. } = self.origin else {
            return;
        };
        let at = self.sections.iter().position(|it| it.id == CORE_INDEX);
        // Where it is, with its blank line: the one before it, or for the first block the one
        // after it.
        let (start, end) = match at {
            Some(at) if self.sections[at].start >= 2 => {
                (self.sections[at].start - 2, self.sections[at].end)
            }
            Some(at) => match self.sections.get(at + 1) {
                Some(next) => (0, next.start),
                None => (0, self.text.len()),
            },
            None => {
                // Without sections, nothing says where the closing line begins.
                let before = index_at.min(self.sections.len()).checked_sub(1);
                let end = match before {
                    Some(at) => self.sections[at].end,
                    None if self.sections.is_empty() => self.text.len(),
                    None => 0,
                };
                (end, end)
            }
        };
        let is_first = start == 0;
        let is_last = end == self.text.len();
        let written = match (index.is_empty(), is_first, is_last) {
            (true, ..) => String::new(),
            (false, false, _) => format!("\n\n{index}"),
            (false, true, false) => format!("{index}\n\n"),
            (false, true, true) => index.to_owned(),
        };
        self.text.replace_range(start..end, &written);

        let knows_sections = !self.sections.is_empty();
        let place = at.unwrap_or(index_at.min(self.sections.len()));
        if let Some(at) = at {
            self.sections.remove(at);
        }
        for section in &mut self.sections[place..] {
            section.start = section.start - end + start + written.len();
            section.end = section.end - end + start + written.len();
        }
        if knows_sections && !index.is_empty() {
            let from = if is_first { start } else { start + 2 };
            let section = PromptSection::new(CORE_INDEX, from, from + index.len());
            self.sections.insert(place, section);
        }

        let size = self.sizes.iter().position(|size| size.id == CORE_INDEX);
        if index.is_empty() {
            if let Some(at) = size {
                self.sizes.remove(at);
            }
            return;
        }
        let bytes = index.len() + if is_first { 0 } else { 2 };
        let at = size.unwrap_or_else(|| {
            let before = place.checked_sub(1).map(|at| &self.sections[at].id);
            let before = self.sizes.iter().position(|it| Some(&it.id) == before);
            let at = before.map_or(0, |at| at + 1);
            self.sizes.insert(
                at,
                Size {
                    id: CORE_INDEX.to_owned(),
                    bytes: 0,
                    tokens: 0,
                },
            );
            at
        });
        self.sizes[at].bytes = bytes;
        self.sizes[at].tokens = estimate_tokens(bytes);
    }

    /// A copy carrying different text, for a caller that must scrub secrets
    /// before the prompt is stored and hashed.
    ///
    /// The per-contribution breakdown stays as rendered, because a rewrite of
    /// the whole text cannot attribute its change to one contribution; the
    /// total and budget checks derive from the new text. The sections are
    /// dropped: their ranges were measured on the old one.
    #[must_use]
    pub fn with_text(&self, text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            sizes: self.sizes.clone(),
            sections: Vec::new(),
            sources: self.sources.clone(),
            cwd: self.cwd.clone(),
            origin: Origin::Foreign { shared: None },
            system_prompt_warn_limit: self.system_prompt_warn_limit,
        }
    }

    /// [`with_text`](Self::with_text) of this text passed through `rewrite`,
    /// keeping the sections.
    ///
    /// The text is always the whole of it rewritten at once, so the rewrite sees
    /// no less than it would on a request. The ranges are found again by
    /// rewriting each block and each join alone. Where those do not add up to the
    /// whole, because a match straddled two of them, no range can be trusted and
    /// none is kept. The line the pattern redactor adds to a string it changed
    /// belongs to no block, so it is left out of that sum.
    #[must_use]
    pub(crate) fn rewritten(&self, rewrite: impl Fn(&mut String)) -> Self {
        let rewritten = |piece: &str| {
            let mut after = piece.to_owned();
            rewrite(&mut after);
            let kept = unannounced(piece, &after).len();
            after.truncate(kept);
            after
        };
        let mut text = self.text.clone();
        rewrite(&mut text);
        let mut pieced = String::new();
        let mut sections = Vec::with_capacity(self.sections.len());
        let mut at = 0;
        for section in &self.sections {
            pieced.push_str(&rewritten(&self.text[at..section.start]));
            let start = pieced.len();
            pieced.push_str(&rewritten(&self.text[section.start..section.end]));
            sections.push(PromptSection::new(&section.id, start, pieced.len()));
            at = section.end;
        }
        pieced.push_str(&rewritten(&self.text[at..]));
        if pieced != unannounced(&self.text, &text) {
            sections.clear();
        }
        let mut origin = self.origin.clone();
        match &mut origin {
            Origin::Rendered { pieces, .. } => {
                for piece in pieces {
                    piece.text = rewritten(&piece.text);
                    piece.name = rewritten(&piece.name);
                }
            }
            Origin::Recorded => {}
            Origin::Foreign { shared } => {
                *shared = shared.and_then(|at| {
                    let before = rewritten(&self.text[..at]);
                    text.starts_with(&before).then_some(before.len())
                });
            }
        }
        Self {
            sections,
            origin,
            ..self.with_text(text)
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

/// Whether `sections` are ranges of `text`, in order.
fn fits(sections: &[PromptSection], text: &str) -> bool {
    let mut at = 0;
    sections.iter().all(|section| {
        let is_next = at <= section.start && text.get(section.start..section.end).is_some();
        at = section.end;
        is_next
    })
}

/// Where the block that says where a session works begins, unless nothing is before it.
fn shared_bytes(sections: &[PromptSection]) -> Option<usize> {
    let own = sections.iter().find(|it| it.id == CORE_ENVIRONMENT)?;
    Some(own.start).filter(|start| *start > 0)
}

/// `after`, a rewrite of `before`, without the line the pattern redactor appends
/// to a string it changed. The line comes last, so every range before it holds.
fn unannounced<'a>(before: &str, after: &'a str) -> &'a str {
    if before == after {
        return after;
    }
    match after.rsplit_once("\n[redacted ") {
        Some((body, count))
            if count
                .strip_suffix(" secret(s)]")
                .is_some_and(|count| count.parse::<usize>().is_ok()) =>
        {
            body
        }
        _ => after,
    }
}

pub use servo_agent_sdk::estimate_tokens;

/// The base prompt, as a contribution core registers.
///
/// Being a contribution rather than a literal is what lets another plugin render
/// before it: the environment block a plugin needs above the base uses a negative
/// order, and nothing about the base changes for it.
pub(crate) fn base() -> Arc<dyn PromptContribution> {
    Arc::new(Base)
}

struct Base;

#[async_trait]
impl PromptContribution for Base {
    fn id(&self) -> &'static str {
        "base"
    }

    fn order(&self) -> i32 {
        0
    }

    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock> {
        let summary = if env.step { "" } else { SUMMARY };
        Some(PromptBlock::new(format!(
            "{INTRODUCTION}\n\n{HABITS}{summary}"
        )))
    }
}

/// Where the session works. Another checkout of the same project is told all the rest of
/// the prompt in the same words, so this comes after it and a provider can go on with
/// what it has cached.
fn environment(env: &PromptEnv) -> String {
    format!(
        "Environment:\n- os: {} ({})\n- cwd: {}",
        env.os,
        env.arch,
        clip_cwd(&env.workspace_root)
    )
}

/// One rendered block, with everything needed to place it.
struct Block {
    order: i32,
    priority: i32,
    id: String,
    text: String,
    entries: Option<Vec<PromptEntry>>,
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
pub async fn render(
    env: &PromptEnv,
    contributions: &Contributions,
    commands: &[IndexEntry],
    system_prompt_warn_limit: u64,
) -> Prompt {
    render_with(env, contributions, commands, system_prompt_warn_limit, None).await
}

/// A block the host adds itself, for a session no plugin can describe: an agent is
/// told by its parent what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostBlock {
    /// What the size breakdown calls it.
    pub id: String,
    /// Where it goes, on the scale of
    /// [`PromptContribution::order`](servo_agent_sdk::PromptContribution::order).
    pub order: i32,
    pub text: String,
}

/// Render the prompt with `base` in place of the `core.base` block.
///
/// This is how a child session runs on a system prompt its parent chose: the base
/// is the only block replaced, so every plugin still contributes at its own order
/// and the index and the closing line are still appended. `None` renders the base
/// the plugins registered, which is what [`render`] does.
pub async fn render_with(
    env: &PromptEnv,
    contributions: &Contributions,
    commands: &[IndexEntry],
    system_prompt_warn_limit: u64,
    base: Option<&str>,
) -> Prompt {
    render_with_blocks(
        env,
        contributions,
        commands,
        system_prompt_warn_limit,
        Said {
            base,
            ..Said::default()
        },
    )
    .await
}

/// What the host says in a prompt itself, in place of what is there or besides it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Said<'a> {
    /// The text in place of the `core.base` block.
    pub base: Option<&'a str>,
    /// Blocks placed among the ones the plugins contributed.
    pub added: &'a [HostBlock],
    /// The text in place of the closing line. After an empty one the prompt ends with its
    /// last block.
    pub output_instructions: Option<&'a str>,
    /// Whether the blocks of plugins are left out, but for those of the host itself.
    pub bare: bool,
    /// What a line of the session's `bash` can run, which says how its commands are used and
    /// whether the machine is any of its business.
    pub reach: Reach,
}

/// Render the prompt as [`render_with`] does, with everything the host says itself.
pub async fn render_with_blocks(
    env: &PromptEnv,
    contributions: &Contributions,
    commands: &[IndexEntry],
    system_prompt_warn_limit: u64,
    said: Said<'_>,
) -> Prompt {
    let Said {
        base,
        added,
        output_instructions,
        bare,
        reach,
    } = said;
    let mut replaced = false;
    let mut sources = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    for registered in contributions.prompts() {
        let id = format!("{}.{}", registered.plugin(), registered.item().id());
        if bare && !matches!(id.as_str(), CORE_BASE | CORE_ENVIRONMENT) {
            continue;
        }
        // The replacement takes the place the original block would have had,
        // order and priority included: a base a caller chose renders exactly
        // where the registered one would, and the rest of the prompt is
        // arranged around it as before.
        let (text, entries) = match base {
            Some(base) if id == CORE_BASE => {
                replaced = true;
                (base.to_owned(), None)
            }
            _ => {
                let Some(block) = registered.item().render(env).await else {
                    continue;
                };
                sources.extend(block.instructions);
                (block.text, block.entries)
            }
        };
        blocks.push(Block {
            order: registered.item().order(),
            priority: registered.priority(),
            id,
            text,
            entries,
        });
    }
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
            entries: None,
        });
    }
    blocks.extend(added.iter().map(|block| Block {
        order: block.order,
        priority: i32::MIN,
        id: block.id.clone(),
        text: block.text.clone(),
        entries: None,
    }));
    let index = index_block(commands, reach);
    if !index.is_empty() {
        // `i32::MAX` puts the index after every block that chose its order, which is
        // what keeps the heading last without a second sort.
        blocks.push(Block {
            order: INDEX_ORDER,
            priority: i32::MAX,
            id: CORE_INDEX.to_owned(),
            text: index,
            entries: Some(commands.iter().map(index_entry).collect()),
        });
    }
    // Stable, so blocks that share an order and a priority keep registration order.
    blocks.sort_by_key(|block| (block.order, block.priority));
    // A base a caller chose says itself what the model needs to know.
    let wants_environment = base.is_none() || reach == Reach::CommandsAndShell;
    if wants_environment && blocks.iter().any(|block| block.id == CORE_BASE) {
        blocks.push(Block {
            order: i32::MAX,
            priority: i32::MAX,
            id: CORE_ENVIRONMENT.to_owned(),
            text: environment(env),
            entries: None,
        });
    }

    let mut text = String::new();
    let mut sizes: Vec<Size> = Vec::new();
    let mut sections = Vec::new();
    let mut pieces = Vec::new();
    let mut index_at = 0;
    for block in &blocks {
        let separator = if text.is_empty() { 0 } else { 2 };
        if separator > 0 {
            text.push_str("\n\n");
        }
        let start = text.len();
        text.push_str(&block.text);
        // A block with nothing in it has no lines to name.
        if !block.text.is_empty() {
            sections.push(PromptSection::new(&block.id, start, text.len()));
            if block.order <= INDEX_ORDER && block.id != CORE_INDEX {
                index_at = sections.len();
            }
            // The base is Servo's own words, or those an agent was started with, and a
            // session goes on with the ones it has. A new folder is told on its own.
            if block.id != CORE_BASE && block.id != CORE_ENVIRONMENT {
                pieces.extend(pieces_of(block));
            }
        }
        // The separator belongs to the block it introduces, so every byte is
        // counted exactly once.
        push_size(&mut sizes, &block.id, text.len() - start + separator);
    }

    // A text of the user's own is not held to the budget of the base.
    let (id, closing) = output_instructions.map_or((CORE_BASE, CLOSING), |own| {
        (CORE_OUTPUT_INSTRUCTIONS, own.trim())
    });
    if !closing.is_empty() {
        // Degenerate case: a set with no base block renders the closing line alone.
        let separator = if text.is_empty() { 0 } else { 2 };
        text.push_str(&"\n\n"[..separator]);
        text.push_str(closing);
        sections.push(PromptSection::new(
            id,
            text.len() - closing.len(),
            text.len(),
        ));
        push_size(&mut sizes, id, closing.len() + separator);
        if output_instructions.is_some() {
            pieces.push(Piece::block(id, closing, false));
        }
    }

    Prompt {
        text,
        sizes,
        sections,
        sources,
        cwd: env.workspace_root.clone(),
        origin: Origin::Rendered { pieces, index_at },
        system_prompt_warn_limit,
    }
}

/// `block`, and each thing it names.
fn pieces_of(block: &Block) -> impl Iterator<Item = Piece> {
    let whole = Piece::block(&block.id, &block.text, block.entries.is_some());
    let entries = block.entries.iter().flatten();
    std::iter::once(whole).chain(entries.map(|entry| piece_of(&block.id, entry)))
}

/// One thing that the block `id` names.
fn piece_of(id: &str, entry: &PromptEntry) -> Piece {
    Piece {
        block: id.to_owned(),
        kind: Some(entry.kind.clone()),
        name: entry.name.clone(),
        text: entry.text.clone(),
        document: entry.document,
        listed: false,
    }
}

/// The line of one command in the index.
fn index_entry(entry: &IndexEntry) -> PromptEntry {
    let line = format!("- {}: {}", entry.name, entry.summary);
    PromptEntry::line("command", &entry.name, line)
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
fn index_block(commands: &[IndexEntry], reach: Reach) -> String {
    let lines: Vec<String> = commands.iter().map(|it| index_entry(it).text).collect();
    match reach {
        Reach::Commands if !lines.is_empty() => {
            format!("{WITHOUT_SHELL_INTRODUCTION}\n\n{}", lines.join("\n"))
        }
        _ => index_text(&lines),
    }
}

/// The index of these `lines`.
fn index_text<S: AsRef<str>>(lines: &[S]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = lines.iter().map(AsRef::as_ref).collect();
    format!("{INDEX_INTRODUCTION}\n\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests;
