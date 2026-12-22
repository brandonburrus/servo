//! The slash commands the terminal surface contributes.
//!
//! They are written against [`FrontendServices`] rather than against this
//! crate, so the same `/model` runs in a surface that draws its transcript with
//! another toolkit. Registration is the plugin's job; this is only the list.

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalRecord, ApprovalReport, BuildInfo, CommandDoc,
    ConfigApply, ConfigChange, ConfigEntry, CreateOpts, Error, ForkOpts, FrontendServices,
    InspectedMessage, Inspection, ListFilter, NetworkGrant, Page, PageRow, PickItem, PluginApply,
    PluginContributionsListing, PluginListing, PluginToggle, PromptReport, PromptSize,
    ReasoningInfo, ReloadReport, Result, ResumeOpts, ResumeTarget, SessionHandle, SessionManager,
    SessionMeta, SlashCommand, ThemeList, TurnReason,
};

use crate::clipboard::{self, Copied};
use crate::frontend::here;
use crate::keymap::{Key, KeyAction};
use crate::list;
use crate::view::MARK;

/// The commands this surface contributes, in the order `/help` lists them.
pub(crate) fn builtins() -> Vec<Arc<dyn SlashCommand>> {
    builtins_with(None)
}

/// The builtins with the host's build facts, which `/changelog` reports.
pub(crate) fn builtins_with(build_info: Option<BuildInfo>) -> Vec<Arc<dyn SlashCommand>> {
    vec![
        Arc::new(New),
        Arc::new(Resume),
        Arc::new(Fork),
        Arc::new(Rename),
        Arc::new(Copy),
        Arc::new(Model),
        Arc::new(SystemPrompt),
        Arc::new(Inspect),
        Arc::new(Effort),
        Arc::new(Plugin),
        Arc::new(Permissions),
        Arc::new(Sandbox),
        Arc::new(Themes),
        Arc::new(Keybinds),
        Arc::new(Config),
        Arc::new(Changelog::new(build_info)),
        Arc::new(Reload),
        Arc::new(Help),
        Arc::new(Quit),
    ]
}

/// `/help`: what this build can be asked to do, command by command.
struct Help;

#[async_trait]
impl SlashCommand for Help {
    fn name(&self) -> &str {
        "help"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "Show this help message, or view the help of a specific command"
    }

    fn details(&self) -> &str {
        "With no argument it lists every command this build has, with the arguments \
         each one takes, under **Slash Commands**, then the common shortcuts and \
         their default keys under **Shortcuts**. With a name it says what that \
         command does, and a command's other spellings reach it too, so `/help q` \
         answers for `/help quit`. A command with subcommands lists them, and \
         `/help <command> <subcommand>` or `/help /<command> <subcommand>` explains \
         one. For a skill it shows its metadata and reference files."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let docs = services.slash_docs();
        match args.trim() {
            // Asked for nothing it answers with the whole list, and asked for a
            // name it answers for that name alone: one list read two ways, so a
            // command that can be typed can be explained.
            "" => services.print(&listing(docs, terminal_width())),
            name => services.print(&explained_at(&docs, name, terminal_width())),
        }
        Ok(())
    }
}

/// The editorial order `/help` and slash completion share: sessions, models,
/// daily drivers, security, and configuration and updates, with help and quit at
/// the end. Skills are not listed here: they follow every other command.
const LISTED: [&str; 25] = [
    "new",
    "resume",
    "fork",
    "rename",
    "copy",
    "model",
    "effort",
    "mcp",
    "worktree",
    "branch",
    "undo",
    "btw",
    "compact",
    "plugin",
    "permissions",
    "sandbox",
    "system-prompt",
    "inspect",
    "theme",
    "keybinds",
    "config",
    "changelog",
    "reload",
    "help",
    "quit",
];

/// Rank every command by the canonical cross-surface order. Known commands take
/// their listed slot, unknown ordinary commands follow the listed ones, other
/// kinds follow in the order they first appear, and skills follow everything.
pub(crate) fn canonical_ranks(items: &[(&str, Option<&str>)]) -> Vec<usize> {
    let mut kinds: Vec<&str> = Vec::new();
    for &(_, kind) in items {
        if let Some(kind) = kind
            && kind != "Skill"
            && !kinds.contains(&kind)
        {
            kinds.push(kind);
        }
    }
    items
        .iter()
        .map(|&(name, kind)| {
            if let Some(slot) = LISTED.iter().position(|listed| *listed == name) {
                return slot * 10;
            }
            match kind {
                Some("Skill") => 3000,
                Some(kind) => {
                    let index = kinds.iter().position(|known| *known == kind).unwrap_or(0);
                    2000 + index * 10
                }
                None => 1000,
            }
        })
        .collect()
}

/// What `/help` says, from the commands the build registered.
///
/// It is written from the same list the loop routes against, so a command cannot
/// be added without appearing here or removed without leaving. Ordinary commands
/// sit under **Slash Commands**. One row per command, two columns and no headers:
/// the command a reader can type, with the arguments it takes, and what asking
/// for it does. An alias is a spelling of that command rather than a command of
/// its own, so it is named once, at the end of the description, where a reader
/// who has already read what the command does learns the shorter way to say it.
/// Commands of a kind get a table of their own under the kind's name, placed by
/// the canonical order; a **Shortcuts** list of the prompt gestures and their
/// default keys sits between those tables and skills, and skills end the listing
/// under **Skills**.
fn listing(docs: Vec<CommandDoc>, width: Option<usize>) -> String {
    let keys: Vec<(&str, Option<&str>)> = docs
        .iter()
        .map(|doc| (doc.name.as_str(), doc.kind.as_deref()))
        .collect();
    let ranks = canonical_ranks(&keys);
    let mut pairs: Vec<(usize, CommandDoc)> = ranks.into_iter().zip(docs).collect();
    pairs.sort_by_key(|(rank, _)| *rank);
    let docs: Vec<CommandDoc> = pairs.into_iter().map(|(_, doc)| doc).collect();
    let mut text = String::new();
    let mut start = 0;
    let mut shortcuts_written = false;
    while start < docs.len() {
        let kind = docs[start].kind.clone();
        let end = start
            + docs[start + 1..]
                .iter()
                .position(|doc| doc.kind != kind)
                .map_or(docs.len() - start, |offset| offset + 1);
        if kind.as_deref() == Some("Skill") && !shortcuts_written {
            push_section(&mut text, "Shortcuts", &shortcuts(width));
            shortcuts_written = true;
        }
        let table = table(&docs[start..end], width);
        match kind {
            Some(kind) => push_section(&mut text, &format!("{kind}s"), &table),
            None => push_section(&mut text, "Slash Commands", &table),
        }
        start = end;
    }
    if !shortcuts_written {
        push_section(&mut text, "Shortcuts", &shortcuts(width));
    }
    text
}

/// Append a headed table to the listing, leaving one blank line before it.
fn push_section(text: &mut String, heading: &str, table: &str) {
    if !text.is_empty() {
        text.push('\n');
    }
    let _ = write!(text, "**{}**\n\n{}", cell(heading), table);
}

/// The common shortcuts the listing teaches, in the compact key-and-action
/// phrasing of Claude Code's shortcut list. The keys come from the keymap's
/// defaults so the listing names what the prompt listens for.
fn shortcut_rows() -> Vec<Shortcut> {
    let key = |action: KeyAction| {
        Key::parse(action.def().keys[0])
            .expect("a default key is one this surface parses")
            .spelled()
    };
    vec![
        Shortcut {
            key: "@".to_owned(),
            action: "for file mentions".to_owned(),
        },
        Shortcut {
            key: "!".to_owned(),
            action: "for shell commands".to_owned(),
        },
        Shortcut {
            key: "/".to_owned(),
            action: "for commands and skills".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::Edit),
            action: "to edit the prompt in your editor".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::Newline),
            action: "to add a line".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::Complete),
            action: "to complete commands and file mentions".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::SubmitAlternate),
            action: "to queue a message while a turn runs".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::ToggleOutput),
            action: "to expand or collapse the newest output".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::Interrupt),
            action: "to interrupt, clear, or leave".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::Cancel),
            action: "to close a list, cancel a turn, or dismiss a question".to_owned(),
        },
        Shortcut {
            key: format!(
                "{} / {}",
                key(KeyAction::CursorUp),
                key(KeyAction::CursorDown)
            ),
            action: "to recall prompts or move between lines".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::Follow),
            action: "to follow the newest output".to_owned(),
        },
    ]
}

/// One shortcut as the listing shows it: the key as it is pressed and the
/// action it does, written as a phrase continuing the key (`@ for file
/// mentions`, `Ctrl+E to edit the prompt in your editor`).
struct Shortcut {
    key: String,
    action: String,
}

/// The **Shortcuts** section: key and action items flowed into compact
/// borderless columns, the way Claude Code lists its shortcuts, with each key
/// still in inline code for the accent colour. Narrow surfaces fall back to
/// fewer columns and then to one, and items too wide for their column wrap
/// inside it.
fn shortcuts(width: Option<usize>) -> String {
    let entries = shortcut_rows();
    let available = width.map(|width| width.saturating_sub(2 * MARK));
    let columns = match available {
        Some(available) if available >= 84 => 3,
        Some(available) if available >= 44 => 2,
        _ => 1,
    }
    .min(entries.len());
    let gap = 2usize;
    let column_width = match available {
        Some(available) => {
            (available.saturating_sub(gap * columns.saturating_sub(1)) / columns).max(1)
        }
        None => 1_000_000,
    };
    let wrapped: Vec<Vec<ShortcutLine>> = entries
        .iter()
        .map(|shortcut| wrap_shortcut(shortcut, column_width))
        .collect();
    let target = wrapped
        .iter()
        .map(Vec::len)
        .sum::<usize>()
        .div_ceil(columns);
    let mut groups: Vec<Vec<Vec<ShortcutLine>>> = Vec::with_capacity(columns);
    let mut next = 0;
    for column in 0..columns {
        let left = columns - column - 1;
        let mut group = Vec::new();
        if left == 0 {
            group.extend(wrapped[next..].iter().cloned());
            next = wrapped.len();
        } else {
            let mut height = 0;
            while next < wrapped.len() && wrapped.len() - next > left {
                let lines = wrapped[next].len();
                if !group.is_empty() && height + lines > target {
                    break;
                }
                height += lines;
                group.push(wrapped[next].clone());
                next += 1;
                if height >= target {
                    break;
                }
            }
        }
        groups.push(group);
    }
    let height = |group: &[Vec<ShortcutLine>]| group.iter().map(Vec::len).sum::<usize>();
    // Keep the first column as tall as any other so every row starts in the
    // first column: a row opening with padding spaces would read as an indented
    // code block to Markdown.
    for index in (1..groups.len()).rev() {
        while height(&groups[index]) > height(&groups[0]) && !groups[index].is_empty() {
            let moved = groups[index].remove(0);
            groups[index - 1].push(moved);
        }
    }
    let lines: Vec<Vec<ShortcutLine>> = groups
        .into_iter()
        .map(|group| group.into_iter().flatten().collect())
        .collect();
    let rows = lines.iter().map(Vec::len).max().unwrap_or(0);
    let mut text = String::new();
    for row in 0..rows {
        let last = lines
            .iter()
            .rposition(|column| column.get(row).is_some())
            .unwrap_or(0);
        let mut line = String::new();
        for (index, column) in lines.iter().enumerate().take(last + 1) {
            let item = column.get(row);
            if let Some(item) = item {
                line.push_str(&item.markdown);
            }
            if index < last {
                let pad = column_width.saturating_sub(item.map_or(0, |item| item.cells));
                line.push_str(&" ".repeat(pad + gap));
            }
        }
        text.push_str(line.trim_end());
        if row + 1 < rows {
            text.push_str("  \n");
        } else {
            text.push('\n');
        }
    }
    text
}

/// One wrapped line of a shortcut, with its markdown and the cells it draws in.
#[derive(Clone)]
struct ShortcutLine {
    markdown: String,
    cells: usize,
}

/// Wrap a shortcut's action to `room` cells, leaving its key whole on the first
/// line and marking the key as inline code so it takes the accent colour.
fn wrap_shortcut(shortcut: &Shortcut, room: usize) -> Vec<ShortcutLine> {
    let room = room.max(1);
    let mut rest: Vec<&str> = shortcut.action.split_whitespace().collect();
    let mut lines = Vec::new();
    let mut first = true;
    while first || !rest.is_empty() {
        let mut markdown = if first {
            format!("`{}`", shortcut.key)
        } else {
            String::new()
        };
        let mut used = if first { list::cells(&shortcut.key) } else { 0 };
        let mut any_word = false;
        while let Some(word) = rest.first().copied() {
            let word_cells = list::cells(word);
            let separator = usize::from(first || any_word);
            let wider = used + separator + word_cells > room;
            if wider && (any_word || first) {
                break;
            }
            if separator == 1 {
                markdown.push(' ');
            }
            markdown.push_str(word);
            used += separator + word_cells;
            any_word = true;
            rest.remove(0);
        }
        lines.push(ShortcutLine {
            markdown,
            cells: used,
        });
        first = false;
    }
    lines
}

/// One table of commands: a row each, the command as it is typed and what it does.
///
/// The width is the terminal's when it is known, and the descriptions are cut to
/// it. Each table is measured on its own, because a table's first column is as
/// wide as its longest command and so what is left for the second is its own.
fn table(docs: &[CommandDoc], width: Option<usize>) -> String {
    let rows: Vec<Row> = docs
        .iter()
        .map(|doc| Row {
            spelled: listed_spelled(doc),
            summary: doc.summary.clone(),
            aliases: doc
                .aliases
                .iter()
                .map(|alias| format!("/{alias}"))
                .collect(),
        })
        .collect();
    table_rows(&rows, width)
}

/// The subcommands of `/parent`, with their full spellings in the first column.
fn subcommands_table(parent: &str, docs: &[CommandDoc], width: Option<usize>) -> String {
    let rows: Vec<Row> = docs
        .iter()
        .map(|doc| {
            let usage = listed_usage(&doc.usage);
            let spelled = match usage.is_empty() {
                true => format!("{parent} {}", doc.name),
                false => format!("{parent} {} {usage}", doc.name),
            };
            Row {
                spelled,
                summary: doc.summary.clone(),
                aliases: doc
                    .aliases
                    .iter()
                    .map(|alias| format!("{parent} {alias}"))
                    .collect(),
            }
        })
        .collect();
    table_rows(&rows, width)
}

/// A table row before its cells are escaped: the command as it is typed, the
/// description, and the full spellings of its aliases.
struct Row {
    spelled: String,
    summary: String,
    aliases: Vec<String>,
}

/// The rows of one two-column table, with the descriptions cut to `width`.
fn table_rows(rows: &[Row], width: Option<usize>) -> String {
    let room = width.and_then(|width| summary_room(rows, width));
    // An empty header row is how a Markdown table says it has no headers: the
    // surface draws the rows and nothing above them.
    let mut text = String::from("| | |\n| - | - |\n");
    for row in rows {
        let aliases = match row.aliases.is_empty() {
            true => String::new(),
            false => format!(
                " (alias: {})",
                row.aliases
                    .iter()
                    .map(|alias| format!("`{alias}`"))
                    .collect::<Vec<String>>()
                    .join(", ")
            ),
        };
        let description = match room {
            Some(room) => fitted(&row.summary, &aliases, room),
            None => format!("{}{aliases}", row.summary),
        };
        let _ = writeln!(
            text,
            "| `{}` | {} |",
            cell(&row.spelled),
            cell(&description)
        );
    }
    text
}

/// A summary and the alias note after it, cut to `room` cells.
///
/// The summary is what gives way. It is cut before the note is added and before
/// the cell is escaped, so a cut never lands inside the note's code marks. A row
/// whose note would leave the summary less than [`MIN_SUMMARY`] drops the note
/// instead: `/help <name>` still names the alias, and a row that wraps says less.
fn fitted(summary: &str, aliases: &str, room: usize) -> String {
    let note = list::cells(&plain(aliases));
    if list::cells(summary) + note <= room {
        return format!("{summary}{aliases}");
    }
    match room.checked_sub(note) {
        Some(left) if left >= MIN_SUMMARY => format!("{}{aliases}", list::fit(summary, left)),
        _ => list::fit(summary, room),
    }
}

/// The fewest cells a description is cut down to. A row that cannot keep this much
/// is left whole and wraps, because a cut to a word and a mark says nothing.
const MIN_SUMMARY: usize = 12;

/// The longest argument hint the `/help` listing spells out, in cells. A hint
/// longer than this is reduced to `[cmd]` in the listing; `/help <name>` still
/// spells the full usage.
const USAGE_HINT_MAX: usize = 30;

/// The argument hint as a `/help` table spells it: whole, or `[cmd]` when it is
/// longer than the table's hint column allows.
fn listed_usage(usage: &str) -> &str {
    match list::cells(usage) > USAGE_HINT_MAX {
        true => "[cmd]",
        false => usage,
    }
}

/// A command as the `/help` listing spells it: its name and the arguments it
/// takes, with a hint too long for the table reduced to `[cmd]`.
fn listed_spelled(doc: &CommandDoc) -> String {
    let usage = listed_usage(&doc.usage);
    match usage.is_empty() {
        true => format!("/{}", doc.name),
        false => format!("/{} {usage}", doc.name),
    }
}

/// The cells a two-column table spends outside its text: a border and a space on
/// each side of both columns.
const GRID: usize = 7;

/// How many cells a description may take for its row to stay on one line in a
/// terminal `width` cells wide, or `None` when the commands leave too few to cut to.
///
/// It is the width the transcript gives a block — the terminal less the same
/// margin on both sides — less the table's grid and the widest command as the
/// listing spells it, since the table gives the first column what its longest row
/// needs and the second what is left.
fn summary_room(rows: &[Row], width: usize) -> Option<usize> {
    let names = rows.iter().map(|row| list::cells(&row.spelled)).max()?;
    let room = width.checked_sub(2 * MARK + GRID + names)?;
    (room >= MIN_SUMMARY).then_some(room)
}

/// The cells wide the terminal is, when this surface is drawn in one.
fn terminal_width() -> Option<usize> {
    crossterm::terminal::size()
        .ok()
        .map(|(columns, _)| usize::from(columns))
}

/// Markdown with its code marks taken out, which is what a reader's eye counts.
fn plain(markdown: &str) -> String {
    markdown.replace('`', "")
}

/// Text as one Markdown table cell. An unescaped `|` ends the cell, even inside
/// a code span, so a usage such as `[ls | enable <name>]` would otherwise split
/// across the columns.
fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// What `/help <name>` says about one command.
///
/// The name is resolved the way the prompt resolves it, aliases included, so what
/// can be typed can be asked about. A spelling nothing answers to is reported as a
/// name nobody has rather than as a failure, because the person is looking for
/// something they saw somewhere: the list that has it is a keystroke away.
#[cfg(test)]
fn explained(docs: &[CommandDoc], name: &str) -> String {
    explained_at(docs, name, None)
}

/// What `/help <name>` says, with tables cut to the terminal's `width` when known.
///
/// A target may name a subcommand path (`/jobs list`, `jobs list`, `"/jobs list"`),
/// with each word resolved through the command it follows. A command with
/// subcommands lists them; a subcommand is explained like a command of its own.
fn explained_at(docs: &[CommandDoc], name: &str, width: Option<usize>) -> String {
    let words: Vec<String> = name
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|c| c == '"' || c == '\'')
                .trim_start_matches('/')
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect();
    let wanted = words.join(" ");
    let Some(first) = words.first() else {
        return format!(
            "There is no command named `/{wanted}`; `/help` lists the ones this build has"
        );
    };
    let Some(top) = docs
        .iter()
        .find(|doc| doc.name == *first || doc.aliases.contains(first))
    else {
        return format!(
            "There is no command named `/{wanted}`; `/help` lists the ones this build has"
        );
    };
    let mut chain: Vec<&CommandDoc> = vec![top];
    for (at, word) in words.iter().enumerate().skip(1) {
        let parent = *chain.last().expect("the chain starts with a command");
        let Some(next) = parent
            .subcommands
            .iter()
            .find(|doc| doc.name == *word || doc.aliases.contains(word))
        else {
            let parent_path = canonical_path(&chain);
            let shown = format!("{parent_path} {}", words[at..].join(" "));
            return format!(
                "There is no subcommand named `{shown}`; `/help {parent_path}` lists the ones it has"
            );
        };
        chain.push(next);
    }
    let doc = *chain.last().expect("the chain starts with a command");
    let path = canonical_path(&chain);
    let mut text = match doc.usage.is_empty() {
        true => format!("**`{path}`**\n\n{}", doc.summary),
        false => format!("**`{path} {}`**\n\n{}", doc.usage, doc.summary),
    };
    if !doc.details.is_empty() {
        let _ = write!(text, "\n\n{}", doc.details);
    }
    if !doc.aliases.is_empty() {
        let parent = match chain.len() {
            1 => String::new(),
            _ => canonical_path(&chain[..chain.len() - 1]),
        };
        let _ = write!(
            text,
            "\n\nOther spellings: {}",
            spellings_at(&parent, &doc.aliases)
        );
    }
    if !doc.subcommands.is_empty() {
        let _ = write!(
            text,
            "\n\n**Subcommands**\n\n{}",
            subcommands_table(&path, &doc.subcommands, width)
        );
    }
    text
}

/// The canonical spelling of a resolved command path: `/jobs`, `/jobs logs`.
fn canonical_path(chain: &[&CommandDoc]) -> String {
    format!(
        "/{}",
        chain
            .iter()
            .map(|doc| doc.name.as_str())
            .collect::<Vec<&str>>()
            .join(" ")
    )
}

/// How a list of aliases reads inside a sentence: `` `/exit`, `/q` ``. Under a
/// parent command each alias carries the parent's path: `` `/jobs list` ``.
fn spellings_at(parent: &str, aliases: &[String]) -> String {
    aliases
        .iter()
        .map(|alias| match parent.is_empty() {
            true => format!("`/{alias}`"),
            false => format!("`{parent} {alias}`"),
        })
        .collect::<Vec<String>>()
        .join(", ")
}

/// `/new`: a session of its own, with nothing carried over but this surface.
struct New;

#[async_trait]
impl SlashCommand for New {
    fn name(&self) -> &str {
        "new"
    }

    /// Clearing the screen and starting from nothing is the same thing here: the
    /// model's context is the session's log, and the session that held it is kept
    /// rather than emptied, so a clear never costs a conversation.
    fn aliases(&self) -> &[&str] {
        &["clear"]
    }

    fn summary(&self) -> &str {
        "Start a fresh session in this directory and switch to it"
    }

    fn details(&self) -> &str {
        "The session starts in this directory with a log of its own. Nothing is \
         carried over but the surface: the transcript this one showed stays out of \
         the new session, and the session it replaces is closed when the switch \
         finishes. It is kept, and the new screen names it, so `/resume` brings it \
         back."
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // Asked before the switch, because the session is closed by it. One that
        // committed nothing has no log to come back to, and is not named: a session
        // that only ran commands for the person committed those.
        let previous = match session.snapshot().await {
            Ok(snapshot) if !snapshot.turns.is_empty() || snapshot.session.is_some() => {
                Some(session.id())
            }
            _ => None,
        };
        let opened = services
            .manager()
            .create(CreateOpts::none().with_cwd(here()?))
            .await?;
        say_warnings(services, &opened.warnings);
        if let Some(id) = previous {
            services.print(&format!(
                "The previous session is `{id}`; `/resume {id}` opens it again."
            ));
        }
        services.switch_to(opened.session).await
    }
}

/// `/copy`: the words of a reply, on the clipboard.
struct Copy;

#[async_trait]
impl SlashCommand for Copy {
    fn name(&self) -> &str {
        "copy"
    }

    fn summary(&self) -> &str {
        "Copy the last reply to the clipboard"
    }

    fn usage(&self) -> &str {
        "[n]"
    }

    fn details(&self) -> &str {
        "Copies what the model said last in its newest turn, as the Markdown it wrote \
         rather than as it is drawn. With a number it copies the reply that many turns \
         back, so `/copy 2` is the one before. It uses the machine's own clipboard tool \
         where the surface runs on the machine the person is at, and asks the terminal \
         to do it over `ssh` or where there is no tool; a terminal that does not allow \
         that ignores the request, and nothing says so."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let back = match args.trim() {
            "" => 1,
            number => number
                .parse::<usize>()
                .ok()
                .filter(|back| *back > 0)
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "`/copy` takes the number of a reply counting back from the newest, \
                         such as `/copy 2`, and not `{number}`"
                    ))
                })?,
        };
        let mut stream = session.subscribe(Some(0)).await?;
        let said = clipboard::said(&mut stream);
        let text = clipboard::reply(&said, back).map_err(Error::Invalid)?;
        let (text, left_out) = clipboard::plain(&text);
        let size = text.chars().count();
        let left_out = match left_out {
            0 => String::new(),
            1 => " One control character was left out.".to_owned(),
            count => format!(" {count} control characters were left out."),
        };
        match clipboard::copy(&text).await.map_err(Error::Other)? {
            Copied::Tool(program) => {
                services.print(&format!(
                    "Copied the reply, {size} characters, with `{program}`.{left_out}"
                ));
            }
            Copied::Terminal => services.print(&format!(
                "Asked the terminal to copy the reply, {size} characters. Nothing says it \
                 did: a terminal that does not allow it ignores the request.{left_out}"
            )),
        }
        Ok(())
    }
}

/// `/resume`: a session this directory already ran.
struct Resume;

#[async_trait]
impl SlashCommand for Resume {
    fn name(&self) -> &str {
        "resume"
    }

    fn summary(&self) -> &str {
        "Open a session this directory already ran"
    }

    fn usage(&self) -> &str {
        "[session-id]"
    }

    fn details(&self) -> &str {
        "With no argument it lists the sessions this directory has run, newest first, \
         and opens the one picked. With an id it opens that session directly and \
         shows no list; a prefix of the id is enough while only one session answers \
         to it. A session another process is writing is reported rather than opened."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let here = here()?;
        let target = match args.trim() {
            "" => match choose(services, &here).await? {
                Some(target) => target,
                None => return Ok(()),
            },
            id => ResumeTarget::from_arg(Some(id)),
        };
        let opts = ResumeOpts::new(target, here);
        match services.manager().resume(opts).await {
            Ok(opened) => {
                say_warnings(services, &opened.warnings);
                services.switch_to(opened.session).await
            }
            // Another process is writing this session, so this one cannot be
            // shown instead: the person is told which process to go back to.
            Err(error @ Error::Locked(_)) => {
                services.print(&format!("{error}"));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

/// `/fork`: this session copied up to a finished turn, as a session of its own.
struct Fork;

#[async_trait]
impl SlashCommand for Fork {
    fn name(&self) -> &str {
        "fork"
    }

    fn summary(&self) -> &str {
        "Copy this session up to a finished turn into a new one and switch to it"
    }

    fn usage(&self) -> &str {
        "[turn]"
    }

    fn details(&self) -> &str {
        "With no argument the copy ends on the latest turn that finished; with a number \
         it ends on that turn, counting from 1 in the order the turns ran. It keeps what \
         was changed after that turn and before the next message, such as the model or \
         a compaction, and leaves out the turns after it. This session is not changed, \
         and `/resume` with its id comes back to it. Refused while a turn is running, \
         because switching away would interrupt it."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let turn = match args.trim() {
            "" => None,
            text => match text.parse::<u32>() {
                Ok(turn) if turn > 0 => Some(turn),
                _ => {
                    services.print(
                        "`/fork` takes a turn counted from 1, or nothing for the latest finished turn",
                    );
                    return Ok(());
                }
            },
        };
        // Switching to the fork closes this session, and closing it mid-turn
        // would interrupt the turn; the person decides that with Esc.
        if running(&*session).await {
            services.print("This session is running a turn; interrupt it with Esc, then fork");
            return Ok(());
        }
        // A session that has not finished a turn may not be stored yet, and the
        // store would answer that it has no such session, which is true and no
        // help: this says what the person can do about it.
        let finished = session
            .snapshot()
            .await?
            .turns
            .iter()
            .any(|turn| turn.reason.is_some());
        if !finished {
            services.print("This session has no finished turn to fork");
            return Ok(());
        }

        // Read before anything is made: a working directory that is gone would fail
        // the resume after the fork is stored, and the fork would be left with
        // nothing said about it.
        let cwd = here()?;
        let source = session.id();
        let opts = ForkOpts::new(source.to_string());
        let opts = match turn {
            Some(turn) => opts.at(turn),
            None => opts,
        };
        let manager = services.manager();
        let forked = manager.fork(opts).await?;
        let said = format!(
            "Forked `{source}` at turn {}{} into `{}`",
            forked.from.turn,
            ended(forked.reason),
            forked.id
        );
        let opts = ResumeOpts::new(ResumeTarget::Id(forked.id.to_string()), cwd);
        match manager.resume(opts).await {
            Ok(opened) => {
                say_warnings(services, &opened.warnings);
                services.print(&format!(
                    "{said}; `/resume {source}` goes back to the source"
                ));
                services.switch_to(opened.session).await
            }
            // The fork is stored whatever happened to the resume, so it is named
            // rather than lost behind the error.
            Err(error) => {
                services.print(&format!("{said}, but it could not be opened: {error}"));
                Ok(())
            }
        }
    }
}

/// How a turn that did not simply complete ended, for the line that names it.
fn ended(reason: TurnReason) -> &'static str {
    match reason {
        TurnReason::Completed => "",
        TurnReason::Interrupted => " (interrupted)",
        TurnReason::Error => " (ended in an error)",
        TurnReason::Stopped => " (stopped by a plugin)",
    }
}

/// What a list of sessions says about a fork, after its title: a fork starts
/// with its source's first message, so without this the two rows read the same.
fn lineage(meta: &SessionMeta) -> Option<String> {
    meta.forked_from.as_ref().map(|_| "(forked)".to_owned())
}

/// `/rename`: give this session a name.
struct Rename;

#[async_trait]
impl SlashCommand for Rename {
    fn name(&self) -> &str {
        "rename"
    }

    fn summary(&self) -> &str {
        "Give this session a name"
    }

    fn usage(&self) -> &str {
        "<name>"
    }

    fn details(&self) -> &str {
        "The name is what `servo session ls` and `/resume` show for this session in place \
         of the first line of its first message, and it is kept when the session is \
         resumed. It is one line, trimmed and cut to 60 characters. Naming it again \
         replaces the name. It works while a turn is running, and a session that has \
         not had its first message yet has no log to name."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let name = args.trim();
        if name.is_empty() {
            services.print("`/rename` takes the name to give this session: `/rename <name>`");
            return Ok(());
        }
        // A name is a record in the log, not a turn, so it is not held back for
        // the running one: a person names a session while it works.
        match session.rename(name).await {
            Ok(()) => services.print(&format!("The session is now named `{name}`")),
            Err(error) => services.print(&format!("The session could not be renamed: {error}")),
        }
        Ok(())
    }
}

/// `/permissions`: who answers for a refused command, and what has been granted.
struct Permissions;

#[async_trait]
impl SlashCommand for Permissions {
    fn name(&self) -> &str {
        "permissions"
    }

    fn summary(&self) -> &str {
        "Show the approval policy and what has been granted"
    }

    fn details(&self) -> &str {
        "Reports who is asked when the sandbox refuses a command, the headless policy, and every rerun this session was allowed with what it could reach. Each grant covered one run. It is read-only; with `ls` or `list` it reports the same."
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "Show the approval policy and what has been granted")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, `/permissions` does the same."),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !matches!(args.trim(), "" | "ls" | "list") {
            services.print("`/permissions` takes nothing, `ls`, or `list`. It changes nothing.");
            return Ok(());
        }
        let Some(report) = session.approval_report() else {
            services.print("This session has no approval policy to report.");
            return Ok(());
        };
        let approvals = session.snapshot().await?.approvals;
        services.print(&permissions_markdown(report, &approvals));
        Ok(())
    }
}

fn permissions_markdown(report: ApprovalReport, approvals: &[ApprovalRecord]) -> String {
    let mut text = String::from("| | |\n| - | - |\n");
    let asked = if report.asks {
        "you"
    } else {
        "the headless policy"
    };
    let _ = writeln!(text, "| A refused command asks | {asked} |");
    let _ = writeln!(text, "| Headless policy | `{}` |", report.headless.as_str());
    let mut granted = 0;
    for record in approvals {
        let by = match record.resolution {
            Some((ApprovalDecision::Deny, _)) | None => continue,
            Some((_, ApprovalBy::User)) => "you",
            Some((_, ApprovalBy::Policy)) => "policy",
            Some((_, ApprovalBy::Hook)) => "hook",
            _ => "unknown",
        };
        granted += 1;
        let extent = match (&record.resolution, &record.detail.grant) {
            (Some((ApprovalDecision::AllowOnce, _)), Some(grant)) => {
                let mut parts: Vec<String> = grant
                    .write
                    .iter()
                    .map(|path| format!("write `{path}`"))
                    .collect();
                match &grant.network {
                    Some(NetworkGrant::Open) => parts.push("network access".to_owned()),
                    Some(NetworkGrant::Hosts(hosts)) => {
                        parts.extend(hosts.iter().map(|host| format!("connect to `{host}`")));
                    }
                    None => {}
                }
                parts.join(", ")
            }
            _ => "no sandbox".to_owned(),
        };
        let _ = writeln!(
            text,
            "| Granted by {by}, one run | {} |",
            crate::app::plain(&extent)
        );
    }
    if granted == 0 {
        let _ = writeln!(text, "| Granted this session | nothing |");
    }
    text
}

/// `/sandbox`: what confines this session's commands right now.
struct Sandbox;

#[async_trait]
impl SlashCommand for Sandbox {
    fn name(&self) -> &str {
        "sandbox"
    }

    fn summary(&self) -> &str {
        "Show what confines this session's commands"
    }

    fn details(&self) -> &str {
        "Reports the executor, whether commands are sandboxed, the network policy, the writable and protected paths, and whether hosted plugin commands run outside containment. It is read-only and takes no arguments."
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let Some(posture) = session.sandbox() else {
            services.print("This session has no sandbox posture to report.");
            return Ok(());
        };
        // The posture is read once, at startup; what was granted since is in
        // the log.
        let granted = match session.snapshot().await {
            Ok(snapshot) => snapshot
                .approvals
                .iter()
                .filter(|record| {
                    record
                        .resolution
                        .is_some_and(|(decision, _)| decision != ApprovalDecision::Deny)
                })
                .count(),
            Err(_) => 0,
        };
        services.print(&posture_markdown(&posture, granted));
        Ok(())
    }
}

/// `/system-prompt`: the prompt the model reads, and what each part of it costs.
struct SystemPrompt;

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
            .page(Page::text("System prompt", prompt_page(&report)))
            .await
    }
}

/// `/inspect`: every message of the session as the log holds it.
struct Inspect;

#[async_trait]
impl SlashCommand for Inspect {
    fn name(&self) -> &str {
        "inspect"
    }

    fn summary(&self) -> &str {
        "Look through the session's messages and the records behind them"
    }

    fn details(&self) -> &str {
        "Opens a table of every message the session has committed: its id, who said it, its estimated size, the record it was written from, and the commands it ran. Opening a message shows every record about it exactly as the log stores it, with nothing cut. It is read-only, takes no arguments, and does not interrupt a running turn."
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let inspection = session.inspect().await?;
        if inspection.messages.is_empty() {
            services.print("This session has no messages yet");
            return Ok(());
        }
        services.page(inspection_page(&inspection)).await
    }
}

/// What `/inspect` opens: a row per message, and behind each row the records about it.
fn inspection_page(inspection: &Inspection) -> Page {
    let rows: Vec<PageRow> = inspection
        .messages
        .iter()
        .map(|message| {
            let message = message.clone();
            let unread = inspection.unread.clone();
            PageRow::new([
                message.id.to_string(),
                message.role.clone(),
                format!("~{}", message.tokens),
                format!("seq {} {}", message.seq, message.kind),
                commands_cell(&message.commands),
            ])
            .with_detail_lazy(move || records_text(&message, unread.as_deref()))
        })
        .collect();
    let count = rows.len();
    // A problem with the log is on the page's edge as well as in every detail, so a
    // person who reads the table and never opens a row is still told.
    let problem = if inspection.unread.is_some() {
        " · log problem"
    } else {
        ""
    };
    let title = format!(
        "Session · {count} {}{problem}",
        if count == 1 { "message" } else { "messages" }
    );
    Page::table(
        title,
        ["Message", "Role", "Tokens", "Record", "Commands"],
        rows,
    )
}

/// What a message ran, in the width of a cell: nothing, the one command, or how many
/// and the first.
fn commands_cell(commands: &[String]) -> String {
    match commands {
        [] => "-".to_owned(),
        [only] => only.clone(),
        [first, ..] => format!("{} · {first}", commands.len()),
    }
}

/// Every record about a message, in log order, each as the line the log stores it. A
/// record the log had no line for says so where its line would be, and a log that could
/// not be read says why before any of them.
fn records_text(message: &InspectedMessage, unread: Option<&str>) -> String {
    let mut text = String::new();
    if let Some(why) = unread {
        let _ = write!(text, "Problem with the log: {why}\n\n");
    }
    let records: Vec<String> = message
        .records
        .iter()
        .map(|record| match &record.json {
            Some(json) => format!("seq {}  {}\n{json}", record.seq, record.kind),
            None => format!(
                "seq {}  {}: not in the log on disk",
                record.seq, record.kind
            ),
        })
        .collect();
    text.push_str(&records.join("\n\n"));
    text
}

/// What the page `/system-prompt` opens says: how big the prompt is and where the
/// size comes from, then the prompt as the model reads it.
fn prompt_page(report: &PromptReport) -> String {
    let mut text = format!(
        "Prompt  ~{} tokens · base ~{} of {} · warning limit {}\n",
        report.total_tokens,
        report.base_tokens,
        report.base_budget_tokens,
        report.system_prompt_warn_limit
    );
    if let Some(warning) = &report.warning {
        let _ = writeln!(text, "Warning: {warning}");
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
    text.push_str("\nThe prompt, exactly as the model reads it\n\n");
    text.push_str(&report.text);
    text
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

/// The posture as a human-readable block, shared by `/sandbox` and tests.
fn posture_markdown(posture: &servo_agent_sdk::SandboxPosture, granted: usize) -> String {
    let mut text = String::from("| | |\n| - | - |\n");
    let _ = writeln!(text, "| Executor | `{}` |", posture.executor);
    let _ = writeln!(
        text,
        "| Containment | {} |",
        if posture.sandboxed {
            posture.summary.as_str()
        } else {
            "none"
        }
    );
    let unavailable = if posture.available {
        ""
    } else {
        " (unavailable)"
    };
    let _ = writeln!(
        text,
        "| Network | `{}`{} |",
        posture.network.mode.as_str(),
        unavailable
    );
    let allow = posture.network.effective_allow();
    if !allow.is_empty() {
        let _ = writeln!(
            text,
            "| Allow | {} |",
            allow
                .iter()
                .map(|host| format!("`{host}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !posture.network.deny.is_empty() {
        let _ = writeln!(
            text,
            "| Deny | {} |",
            posture
                .network
                .deny
                .iter()
                .map(|host| format!("`{host}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !posture.writable_paths.is_empty() {
        let _ = writeln!(
            text,
            "| Writable | {} |",
            posture
                .writable_paths
                .iter()
                .map(|path| format!("`{}`", path.display()))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !posture.protected_paths.is_empty() {
        let _ = writeln!(
            text,
            "| Protected | {} |",
            posture
                .protected_paths
                .iter()
                .map(|path| format!("`{}`", path.display()))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if granted > 0 {
        let _ = writeln!(
            text,
            "| Escalations granted | {granted} (see `/permissions`) |"
        );
    }
    if let Some(broker) = &posture.egress_broker {
        let _ = writeln!(text, "| Egress broker | `{broker}` |");
    }
    let _ = writeln!(
        text,
        "| Hosted commands outside containment | {} |",
        if posture.hosted_boundary_outside_containment {
            "yes"
        } else {
            "no"
        }
    );
    text
}

/// The widest a fork's title is drawn in the picker. A row that is too long loses
/// its end, which is where the fork mark is, and a fork starts with its source's
/// title, so the two rows would read the same. This leaves a mark room in the 48
/// cells a row's label has in an 80-column terminal beside the id column.
const FORK_TITLE: usize = 36;

/// What a session's row says: its title, and `(forked)` after it for a fork.
///
/// The title is cut here, apart from the mark, so a long one gives up its own end
/// and not the mark's. A session that was never titled is still named by what it
/// is rather than by the id twice.
fn pick_label(meta: &SessionMeta) -> String {
    let title = meta
        .title
        .clone()
        .unwrap_or_else(|| "Untitled session".to_owned());
    match lineage(meta) {
        Some(mark) => format!("{} {mark}", crate::list::fit(&title, FORK_TITLE)),
        None => title,
    }
}

/// The session `name` names, or the one picked out of a list.
async fn choose(
    services: &dyn FrontendServices,
    here: &std::path::Path,
) -> Result<Option<ResumeTarget>> {
    let listed = services.manager().list(ListFilter::in_dir(here)).await?;
    // A session the walk had to leave out is named before the list is shown: the
    // one the person is looking for may be the one that could not be read.
    say_warnings(services, &listed.warnings);
    if listed.entries.is_empty() {
        services.print("There is no session in this directory to resume");
        return Ok(None);
    }
    let items = listed
        .entries
        .iter()
        .map(|meta| {
            // The title says which session this is and the id says which one it
            // is to `--resume`; a session that was never titled is still named by
            // what it is rather than by the id twice.
            PickItem::new(pick_label(meta))
                .with_detail(format!("{} · {}", when(&meta.updated_at), meta.model))
                .with_trailing(meta.id.to_string())
        })
        .collect();
    let Some(at) = services.pick("Resume which session?", items).await? else {
        return Ok(None);
    };
    Ok(listed
        .entries
        .get(at)
        .map(|meta| ResumeTarget::Id(meta.id.to_string())))
}

/// The months a row can say, in the order a calendar has them.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// How a session's last change reads beside its name.
///
/// A row is a choice between sessions, and two sessions of the same afternoon are
/// told apart by the time and not by the date; two from different weeks are told
/// apart by the date. So a session touched today shows the time it was touched,
/// one from this year shows its day, and one older than that carries its year too.
/// The stamp is the store's, and the store keeps UTC.
fn when(stamp: &str) -> String {
    when_at(stamp, today())
}

/// [`when`] against a clock the caller supplies, in days since the epoch.
fn when_at(stamp: &str, today: i64) -> String {
    let Some((day, clock)) = stamp.split_once('T') else {
        return stamp.to_owned();
    };
    let mut parts = day.split('-');
    let (Some(year), Some(month), Some(date)) = (parts.next(), parts.next(), parts.next()) else {
        return stamp.to_owned();
    };
    let (Ok(year), Ok(month), Ok(date)) = (
        year.parse::<i64>(),
        month.parse::<usize>(),
        date.parse::<i64>(),
    ) else {
        return stamp.to_owned();
    };
    if !(1..=12).contains(&month) {
        return stamp.to_owned();
    }
    let ago = today - days(year, month as i64, date);
    if ago == 0 {
        return clock.get(..5).unwrap_or(clock).to_owned();
    }
    let month = MONTHS[month - 1];
    // The calendar year, not the last twelve months: a session from January says
    // its day in December and its year in January, which is the year the reader is
    // counting in, not a window counting back from today.
    match year == year_of(today) {
        true => format!("{month} {date}"),
        false => format!("{month} {date} {year}"),
    }
}

/// The day a clock says it is, in days since the epoch, which is the unit [`when`]
/// compares in. A stamp the clock cannot be read for is treated as today, so a
/// machine with no clock at all still lists its sessions.
fn today() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| (since.as_secs() / 86_400) as i64)
}

/// The calendar year a day count falls in.
fn year_of(today: i64) -> i64 {
    let mut year = 1970 + today.div_euclid(365);
    while days(year + 1, 1, 1) <= today {
        year += 1;
    }
    while days(year, 1, 1) > today {
        year -= 1;
    }
    year
}

/// Days from the civil calendar, counted from the epoch.
///
/// The store stamps a session with a wall-clock date, and the list compares one
/// date to another; this is that comparison in a day count, which is the one form
/// a date can be subtracted in. It is a dozen lines rather than a dependency for a
/// row that says `14:02`.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// `/model`: which model this session asks.
struct Model;

#[async_trait]
impl SlashCommand for Model {
    fn name(&self) -> &str {
        "model"
    }

    fn summary(&self) -> &str {
        "Show or change the model this session runs"
    }

    fn usage(&self) -> &str {
        "[provider/model]"
    }

    fn details(&self) -> &str {
        "With no argument it reports the model this session will ask: the configured \
         default until the session has run a turn, and the session's own choice after \
         that. With a name it switches the provider and model the session asks; a \
         name that does not resolve leaves the session on the model it had. A switch \
         is applied between turns, so a turn already running has to be interrupted \
         first."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // A model change is applied between turns, so asking for one mid-turn would
        // wait for that turn with the screen frozen and the keys unrouted. The
        // command says so instead of hanging: the turn can be interrupted with Esc,
        // and the change then goes through.
        if running(&*session).await {
            services.print(
                "This session is running a turn; interrupt it with Esc, then change the model",
            );
            return Ok(());
        }
        let wanted = match args.trim() {
            // Asked for nothing, the command answers rather than prompting: the
            // model in use is a fact about the session, and the one place to read
            // it should not be a menu that changes it. It is the session's answer
            // and not the log's, so a session that has not sent a turn yet — the
            // state every surface opens in — still reports the model it would ask.
            "" => {
                let model = session.model();
                services.print(&match model.is_empty() {
                    true => "No model is known for this session".to_owned(),
                    false => format!("Model is currently set to `{model}`"),
                });
                return Ok(());
            }
            name => name.to_owned(),
        };
        // A model that does not resolve leaves the session on the one it had: the
        // session is the one that decides, so the command asks and reports. The
        // switch can also fail for a reason that has nothing to do with the name,
        // such as the log refusing `model.changed`, so the error is quoted rather
        // than read as a verdict on what was typed.
        match session.set_model(&wanted).await {
            Ok(info) => services.print(&format!("The model is now `{}`", info.model)),
            Err(error) => {
                services.print(&format!(
                    "The model could not be switched to `{wanted}`: {error}"
                ));
            }
        }
        Ok(())
    }
}

/// `/effort`: the reasoning effort the next turns ask for.
struct Effort;

#[async_trait]
impl SlashCommand for Effort {
    fn name(&self) -> &str {
        "effort"
    }

    fn aliases(&self) -> &[&str] {
        &["thinking"]
    }

    fn summary(&self) -> &str {
        "Show or change the reasoning effort this session asks for"
    }

    fn usage(&self) -> &str {
        "[level]"
    }

    fn details(&self) -> &str {
        "With no argument it reports the reasoning effort the next turns ask for and \
         the levels this model supports. With a level it switches the effort and \
         remembers it for the current provider and model, so switching models and \
         back restores it; a level this model does not support is refused and leaves \
         the session unchanged, and a model that declares no levels refuses every \
         level. A change is applied between turns, so a turn already running has to \
         be interrupted first."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let info = session.reasoning();
        let level = args.trim();
        if level.is_empty() {
            services.print(&reasoning_readout(&info));
            return Ok(());
        }
        if running(&*session).await {
            services.print(
                "This session is running a turn; interrupt it with Esc, then change the reasoning effort",
            );
            return Ok(());
        }
        match session.set_reasoning(Some(level)).await {
            Ok(info) => services.print(&match info.effort.as_deref() {
                Some(effort) => format!("The reasoning effort is now `{effort}`"),
                None => "No reasoning effort is set".to_owned(),
            }),
            Err(error) => {
                services.print(&format!(
                    "The reasoning effort could not be set to `{level}`: {error}"
                ));
            }
        }
        Ok(())
    }
}

/// What `/effort` reports with nothing after it: the effective level and the
/// levels this model supports, or the plain reason there is none to report.
fn reasoning_readout(info: &ReasoningInfo) -> String {
    let mut text = match &info.effort {
        Some(effort) => format!("Reasoning effort is currently set to `{effort}`"),
        None => "No reasoning effort is set".to_owned(),
    };
    if info.supported.is_empty() {
        text.push_str(". This model declares no reasoning levels");
    } else {
        let levels = info
            .supported
            .iter()
            .map(|level| format!("`{level}`"))
            .collect::<Vec<_>>()
            .join(", ");
        text.push_str(&format!(". This model supports: {levels}"));
    }
    text
}

/// Whether a turn is in flight, asked of the session and not of the screen.
///
/// The log only gains a turn's reason once it is over, and a turn whose hooks are
/// still running has not committed `turn.started` yet: neither is the question a
/// command is asking. `wait_idle` is: it hands back the turn that ended and stays
/// pending while one runs, so a probe of no duration tells them apart without
/// waiting for the turn to finish.
pub(crate) async fn running(session: &dyn SessionHandle) -> bool {
    tokio::time::timeout(std::time::Duration::ZERO, session.wait_idle())
        .await
        .is_err()
}

/// The name `/keybinds` is routed by: the surface opens its own screen for it.
pub(crate) const KEYBINDS: &str = "keybinds";

/// `/keybinds`: every key this surface answers, searchable and changeable.
struct Keybinds;

#[async_trait]
impl SlashCommand for Keybinds {
    fn name(&self) -> &str {
        KEYBINDS
    }

    fn usage(&self) -> &str {
        "[filter]"
    }

    fn summary(&self) -> &str {
        "Show, search, and change the keys of this surface"
    }

    fn details(&self) -> &str {
        "Opens a screen listing every key the terminal answers, with the place it works \
         in and the action it runs. Typing narrows the list to the keys, contexts, or \
         actions that match, and a filter after the name starts it narrowed. Enter on a \
         row waits for the key to give it; a key another action already runs is named \
         and asked about before it moves. Ctrl+R puts a row back on its own keys. A \
         change is written to `keybinds.json` and applies at once; Esc closes the screen."
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // The terminal runs this command itself, so it never gets here; another
        // surface has no such screen to open.
        Err(Error::Invalid(
            "`/keybinds` opens the terminal surface's keybinds screen".to_owned(),
        ))
    }
}

/// `/changelog`: the release notes this build shipped with.
struct Changelog {
    build_info: Option<BuildInfo>,
}

impl Changelog {
    fn new(build_info: Option<BuildInfo>) -> Self {
        Self { build_info }
    }
}

#[async_trait]
impl SlashCommand for Changelog {
    fn name(&self) -> &str {
        "changelog"
    }

    fn usage(&self) -> &str {
        ""
    }

    fn summary(&self) -> &str {
        "Show the changelog for the running version"
    }

    fn details(&self) -> &str {
        "With no argument it prints the release notes embedded in this build, headed \
         with the running version. A build without an embedded changelog, or a host \
         that supplied no build information, says so instead of showing an empty view."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            return Err(Error::Invalid("`/changelog` takes no arguments".to_owned()));
        }
        let version = self
            .build_info
            .as_ref()
            .and_then(BuildInfo::version_line)
            .filter(|version| !version.trim().is_empty());
        let changelog = self
            .build_info
            .as_ref()
            .and_then(BuildInfo::changelog)
            .filter(|changelog| !changelog.trim().is_empty());
        match (version, changelog) {
            (Some(version), Some(changelog)) => {
                services.print(&format!(
                    "# Changelog for Servo {version}\n\n{}",
                    changelog.trim_end()
                ));
            }
            (Some(version), None) => services.warn(&format!(
                "No changelog is installed for Servo {version}; this build has no \
                 embedded changelog snapshot."
            )),
            (None, _) => services
                .warn("No changelog is installed: this host did not provide build information."),
        }
        Ok(())
    }
}

/// `/reload`: rebuild config and plugin contributions for later turns.
struct Reload;

#[async_trait]
impl SlashCommand for Reload {
    fn name(&self) -> &str {
        "reload"
    }

    fn summary(&self) -> &str {
        "Reload config, plugins, and the system prompt"
    }

    fn details(&self) -> &str {
        "Re-reads config and plugin registrations, re-renders the system prompt, and \
         rebuilds the session's hooks, commands, provider, executor, and context policy \
         for subsequent turns. It is idle-only: a turn or plugin command still running \
         is refused rather than interrupted. A failed reload leaves the previous prompt, \
         plugins, hooks, commands, provider, executor, and policy in place."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            return Err(Error::Invalid(
                "`/reload` takes no arguments; reloading is never partial".to_owned(),
            ));
        }
        match session.reload().await {
            Ok(report) => {
                services.replace_slash_commands(report.slash_commands.clone());
                services.replace_prompt_adornments(report.prompt_adornments.clone());
                services.replace_statuses(report.statuses.clone());
                services.print(&reloaded_markdown(&report));
                Ok(())
            }
            Err(error) => Err(Error::Other(format!(
                "reload failed: {error}; the session kept its previous prompt, plugins, \
                 hooks, commands, provider, executor, and policy"
            ))),
        }
    }
}

/// What a successful `/reload` refreshed, without the prompt or any secret.
fn reloaded_markdown(report: &ReloadReport) -> String {
    let hash = report.system_prompt_sha256.as_str();
    let short = hash.get(..12).unwrap_or(hash);
    let mut text = String::from("**Reloaded**\n\n");
    let _ = writeln!(
        text,
        "The system prompt was re-rendered (`sha256:{short}`) and plugin contributions, \
         commands, provider, executor, and context policy were rebuilt for subsequent turns."
    );
    if report.plugins.is_empty() {
        text.push_str("\nEnabled plugins: none.");
    } else {
        let plugins = report
            .plugins
            .iter()
            .map(|plugin| format!("`{}` {}", plugin.id, plugin.version))
            .collect::<Vec<String>>()
            .join(", ");
        let _ = write!(text, "\nEnabled plugins: {plugins}.");
    }
    let commands = report
        .slash_commands
        .iter()
        .map(|command| format!("`/{}`", command.name()))
        .collect::<Vec<String>>()
        .join(", ");
    let _ = write!(text, "\nSlash commands: {commands}.");
    if !report.warnings.is_empty() {
        text.push_str("\n\n**Warnings**\n");
        for warning in &report.warnings {
            let _ = write!(text, "\n- {warning}");
        }
    }
    text
}

/// `/plugin`: list installed plugins and enable or disable one.
struct Plugin;

#[async_trait]
impl SlashCommand for Plugin {
    fn name(&self) -> &str {
        "plugin"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "List installed plugins, or enable or disable one"
    }

    fn details(&self) -> &str {
        "With no argument, `ls`, or `list` it lists every installed plugin with its state and \
         every contribution kind. `enable` and `disable` write the user config for the \
         named plugin and report its rebuilt contributions. A required plugin, the \
         active frontend plugin, or a plugin providing the selected provider, executor, \
         or context policy is refused before the file is touched. A change to a plugin's \
         own contributions arrives after `/reload`; a plugin that owns a frontend takes \
         effect in the next session."
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List installed plugins")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, `/plugin` does the same."),
            CommandDoc::new("enable", "Enable an installed plugin")
                .with_usage("<name>")
                .with_details(
                    "Writes the user config for the named plugin and reports its rebuilt \
                     contributions. Refused for a required plugin, the active frontend plugin, \
                     or a plugin providing the selected provider, executor, or context policy. \
                     Changes to its own contributions arrive after `/reload`; a plugin that \
                     owns a frontend takes effect in the next session.",
                ),
            CommandDoc::new("disable", "Disable an installed plugin")
                .with_usage("<name>")
                .with_details(
                    "Writes the user config for the named plugin and reports its rebuilt \
                     contributions. Refused for a required plugin, the active frontend plugin, \
                     or a plugin providing the selected provider, executor, or context policy. \
                     Changes to its own contributions arrive after `/reload`; a plugin that \
                     owns a frontend takes effect in the next session.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let words: Vec<&str> = args.split_whitespace().collect();
        let manager = services.manager();
        match words.as_slice() {
            [] | ["ls" | "list"] => {
                let rows = manager.plugins()?;
                services.print(&plugins_markdown(&rows));
                Ok(())
            }
            ["enable", name] => {
                let toggle = manager.set_plugin_enabled_for_session(&_session, name, true)?;
                services.print(&toggle_markdown(&toggle));
                Ok(())
            }
            ["disable", name] => {
                let toggle = manager.set_plugin_enabled_for_session(&_session, name, false)?;
                services.print(&toggle_markdown(&toggle));
                Ok(())
            }
            _ => Err(Error::Invalid(
                "usage: `/plugin`, `/plugin ls` (or `list`), `/plugin enable <name>`, or \
                 `/plugin disable <name>`"
                    .to_owned(),
            )),
        }
    }
}

/// The installed plugins as `/plugin ls` reads them.
fn plugins_markdown(rows: &[PluginListing]) -> String {
    if rows.is_empty() {
        return "No plugins are installed.".to_owned();
    }
    let mut text =
        String::from("| Plugin | State | Contributions | Applies |\n| - | - | - | - |\n");
    for row in rows {
        let state = match (row.enabled, row.required) {
            (true, true) => "enabled (required)",
            (true, false) => "enabled",
            (false, _) => "disabled",
        };
        let _ = writeln!(
            text,
            "| `{}` {} | {state} | {} | {} |",
            row.id,
            row.version,
            contributions_markdown(&row.contributions),
            apply_markdown(row)
        );
    }
    text.push_str(
        "\nEnable or disable with `/plugin enable <name>` or `/plugin disable <name>`. \
         A plugin's own contributions apply after `/reload`; a frontend plugin applies \
         in the next session.",
    );
    text
}

/// Whether a plugin's change reaches this session through `/reload` or a new session.
fn apply_markdown(row: &PluginListing) -> String {
    if row.needs_new_surface() {
        "next session".to_owned()
    } else {
        format!("`{}`", PluginApply::Reload.as_str())
    }
}

/// What one plugin contributes, compact enough for a table row.
fn contributions_markdown(contributions: &PluginContributionsListing) -> String {
    let mut parts = Vec::new();
    let mut add = |label: &str, items: Vec<String>| {
        if !items.is_empty() {
            parts.push(format!("{label}: {}", items.join(", ")));
        }
    };
    add("commands", code_list(&contributions.commands));
    add(
        "hooks",
        contributions
            .hooks
            .iter()
            .map(|hook| format!("`{}` ({})", hook.point, hook.priority))
            .collect(),
    );
    add(
        "prompts",
        contributions
            .prompts
            .iter()
            .map(|prompt| format!("`{}` ({})", prompt.id, prompt.order))
            .collect(),
    );
    add("slash", code_list(&contributions.slash_commands));
    add(
        "adornments",
        contributions
            .prompt_adornments
            .iter()
            .map(|adornment| {
                format!(
                    "`{}` ({}, {})",
                    adornment.id, adornment.slot, adornment.order
                )
            })
            .collect(),
    );
    add(
        "statuses",
        contributions
            .statuses
            .iter()
            .map(|status| format!("`{}` ({})", status.id, status.priority))
            .collect(),
    );
    add("frontends", code_list(&contributions.frontends));
    add("secret stores", code_list(&contributions.secret_stores));
    add("redactors", code_list(&contributions.redactors));
    add("executors", code_list(&contributions.executors));
    add("providers", code_list(&contributions.providers));
    add(
        "context policies",
        code_list(&contributions.context_policies),
    );
    add("external", code_list(&contributions.external_commands));
    match parts.is_empty() {
        true => "-".to_owned(),
        false => parts.join("; "),
    }
}

fn code_list(items: &[String]) -> Vec<String> {
    items.iter().map(|item| format!("`{item}`")).collect()
}

/// What `/plugin enable` or `/plugin disable` did.
fn toggle_markdown(toggle: &PluginToggle) -> String {
    let row = &toggle.plugin;
    let state = match (row.enabled, row.required) {
        (true, true) => "enabled (required)",
        (true, false) => "enabled",
        (false, _) => "disabled",
    };
    let mut text = format!("**Plugin `{}`** {} — {state}\n\n", row.id, row.version);
    let _ = writeln!(
        text,
        "- Contributions: {}",
        contributions_markdown(&row.contributions)
    );
    match (&toggle.config_path, toggle.changed) {
        (Some(path), true) => {
            let _ = writeln!(text, "- Config: wrote `{path}`");
        }
        (Some(path), false) => {
            let _ = writeln!(text, "- Config: `{path}` was already up to date");
        }
        (None, _) => text.push_str("- Config: no path was reported\n"),
    }
    let _ = writeln!(text, "- Applies: {}", toggle.apply.as_str());
    if toggle.changed {
        match toggle.apply {
            PluginApply::Reload => {
                text.push_str("\nRun `/reload` to rebuild the plugin set for this session.");
            }
            PluginApply::NextSession => {
                text.push_str(
                    "\nThis plugin owns a frontend, so the change takes effect in the next \
                     session. Run `/reload` to rebuild the rest of the plugin set for this \
                     session.",
                );
            }
        }
    }
    text
}

/// `/config`: read and write keys of the user config file.
struct Config;

#[async_trait]
impl SlashCommand for Config {
    fn name(&self) -> &str {
        "config"
    }

    fn usage(&self) -> &str {
        "[command]"
    }

    fn summary(&self) -> &str {
        "List the user config, or read, set, or unset one key"
    }

    fn details(&self) -> &str {
        "It reads and writes the user config file only (`~/.servo/config.json`, or \
         `$SERVO_CONFIG`), never a project `.servo.json`. With no argument, `ls`, or \
         `list` it lists every key that file sets. `get` prints one key's value. `set` \
         takes the rest of the line after the key as the value, read as JSON when it \
         parses and as text otherwise; `unset` removes the key. A write is validated \
         first and refused without touching the file. It says when the change applies \
         (after `/reload`, in the next session, or after a restart) and never applies \
         it to the running session. A key is one word: a quoted key segment holding a \
         space is split at the space."
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List every key the user config sets")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, `/config` does the same."),
            CommandDoc::new("get", "Print one key's value")
                .with_usage("<key>")
                .with_details("Reads the key from the user config file."),
            CommandDoc::new("set", "Set one key in the user config")
                .with_usage("<key> <value>")
                .with_details(
                    "Takes the rest of the line after the key as the value, read as JSON when \
                     it parses and as text otherwise. Validated first and refused without \
                     touching the file. Never applies it to the running session.",
                ),
            CommandDoc::new("unset", "Remove one key from the user config")
                .with_usage("<key>")
                .with_details(
                    "Removes the key from the user config file after validating the change.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let manager = services.manager();
        let (verb, rest) = first_word(args);
        let (key, value) = first_word(rest);
        match (verb, key, value) {
            ("" | "ls" | "list", "", "") => {
                let entries = manager.config_list()?;
                services.print(&config_markdown(&entries));
            }
            ("get", key, "") if !key.is_empty() => {
                // A string reads as the text it is; anything else as the JSON
                // `set` would take back.
                services.print(&match manager.config_get(key)? {
                    Some(serde_json::Value::String(text)) => format!("`{key}` is set to `{text}`"),
                    Some(value) => format!("`{key}` is set to `{value}`"),
                    None => format!("The user config does not set `{key}`"),
                });
            }
            ("set", key, value) if !value.is_empty() => {
                // For this session, so `<plugin>.disabled` is refused for what
                // the session is using, as `/plugin` refuses it.
                let change = manager.config_set_for_session(&session, key, value)?;
                services.print(&change_markdown(&change, "Set", "already holds that value"));
            }
            ("unset", key, "") if !key.is_empty() => {
                let change = manager.config_unset_for_session(&session, key)?;
                services.print(&change_markdown(&change, "Removed", "was not set"));
            }
            _ => {
                return Err(Error::Invalid(
                    "usage: `/config`, `/config ls`, `/config get <key>`, \
                     `/config set <key> <value>`, or `/config unset <key>`"
                        .to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// The user config's leaves as `/config ls` reads them.
fn config_markdown(entries: &[ConfigEntry]) -> String {
    if entries.is_empty() {
        return "The user config sets nothing".to_owned();
    }
    let mut text = String::from("| Key | Value |\n| - | - |\n");
    for entry in entries {
        let _ = writeln!(
            text,
            "| `{}` | `{}` |",
            cell(&entry.key),
            cell(&entry.value.to_string())
        );
    }
    text
}

/// What `/config set` or `/config unset` wrote and when it applies, in the
/// words `servo config` uses. A write that changed nothing is one line: there is
/// nothing to apply.
fn change_markdown(change: &ConfigChange, verb: &str, unchanged: &str) -> String {
    if !change.changed {
        return format!("`{}` {unchanged}", change.key);
    }
    let mut text = format!("**{verb} `{}`**\n\n", change.key);
    match &change.config_path {
        Some(path) => {
            let _ = writeln!(text, "- Config: wrote `{path}`");
        }
        None => text.push_str("- Config: no path was reported\n"),
    }
    let _ = writeln!(text, "- Applies: {}", change.apply.as_str());
    match change.apply {
        ConfigApply::Reload => {
            text.push_str("\nRun `/reload` to pick it up in this session.");
        }
        ConfigApply::NextSession => {
            text.push_str("\nIt applies to the next session (`/new` or `/resume`).");
        }
        ConfigApply::Restart => {
            text.push_str("\nRestart servo for it to take effect.");
        }
    }
    text
}

/// The first whitespace-separated word of `text` and the rest of it, trimmed.
fn first_word(text: &str) -> (&str, &str) {
    let text = text.trim();
    text.split_once(char::is_whitespace)
        .map_or((text, ""), |(word, rest)| (word, rest.trim()))
}

/// `/theme`: the colours the surface is drawn in.
struct Themes;

#[async_trait]
impl SlashCommand for Themes {
    fn name(&self) -> &str {
        "theme"
    }

    fn summary(&self) -> &str {
        "Show or change the theme the surface is drawn in"
    }

    fn usage(&self) -> &str {
        "[name]"
    }

    fn details(&self) -> &str {
        "With a name it switches to that theme and saves it as `theme` in the user \
         config (`~/.servo/config.json`, or `$SERVO_CONFIG`); a name that is not a \
         theme is refused and nothing changes. With no argument it opens a list of the \
         built-in themes and the files in the user themes directory \
         (`~/.servo/themes`, or `$SERVO_HOME/themes`) that restyles the screen as the \
         cursor moves: Enter keeps and saves the theme under the cursor, and Esc puts \
         back the one in use and saves nothing. `SERVO_THEME` or `-c theme=` outranks \
         the saved theme the next time servo starts."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let manager = services.manager();
        let list = manager.themes()?;
        match args.trim() {
            "" => choose_theme(services, &*manager, &session, &list).await,
            name => {
                services.print(&match adopt(services, &*manager, &session, &list, name) {
                    Ok(said) | Err(said) => said,
                });
                Ok(())
            }
        }
    }
}

/// The list `/theme` opens, which shows each theme on the screen as the cursor
/// reaches it and settles on one only when it is taken.
async fn choose_theme(
    services: &dyn FrontendServices,
    manager: &dyn SessionManager,
    session: &Arc<dyn SessionHandle>,
    list: &ThemeList,
) -> Result<()> {
    let original = services.theme();
    let items = list
        .entries
        .iter()
        .map(|entry| {
            let item = PickItem::new(entry.name.clone());
            let item = match &entry.error {
                Some(error) => item.with_detail(format!("Cannot be used: {error}")),
                None => item,
            };
            if entry.name == original.name() && entry.error.is_none() {
                item.with_trailing("in use")
            } else if entry.path.is_some() {
                item.with_trailing("yours")
            } else {
                item
            }
        })
        .collect();
    let start = list
        .entries
        .iter()
        .position(|entry| entry.name == original.name() && entry.error.is_none())
        .unwrap_or(0);
    // A row that cannot be used shows the theme in use rather than leaving the
    // last one the cursor passed over on the screen.
    let preview = |row: usize| {
        let shown = match list.entries.get(row) {
            Some(entry) if entry.error.is_none() => manager.theme(&entry.name).ok(),
            _ => None,
        };
        let _ = services.set_theme(shown.unwrap_or_else(|| original.clone()));
    };
    let row = match services
        .pick_previewing("Theme", items, start, &preview)
        .await
    {
        Ok(Some(row)) => row,
        // Backed out of, or the terminal went: the theme in use comes back.
        other => {
            let _ = services.set_theme(original);
            return other.map(|_| ());
        }
    };
    let Some(entry) = list.entries.get(row) else {
        let _ = services.set_theme(original);
        return Ok(());
    };
    // The row is judged by its own error, not by its name: a user file shadowed
    // by a built-in shares the built-in's name, which would otherwise be adopted.
    if let Some(error) = &entry.error {
        let _ = services.set_theme(original);
        services.print(&unusable(&entry.name, error));
        return Ok(());
    }
    match adopt(services, manager, session, list, &entry.name) {
        Ok(said) => services.print(&said),
        Err(said) => {
            let _ = services.set_theme(original);
            services.print(&said);
        }
    }
    Ok(())
}

/// Save `name` as the theme and draw in it, giving back what to say: the
/// confirmation, or why nothing changed.
fn adopt(
    services: &dyn FrontendServices,
    manager: &dyn SessionManager,
    session: &Arc<dyn SessionHandle>,
    list: &ThemeList,
    name: &str,
) -> std::result::Result<String, String> {
    let theme = usable(manager, list, name)?;
    // Written as a JSON string, because a name made of digits would otherwise be
    // read as a number.
    let value = serde_json::Value::String(name.to_owned()).to_string();
    manager
        .config_set_for_session(session, "theme", &value)
        .map_err(|error| format!("The theme could not be saved: {error}"))?;
    services
        .set_theme(theme)
        .map_err(|error| format!("The theme could not be applied: {error}"))?;
    let mut said = format!("The theme is now `{name}`");
    if let Some(by) = &list.overridden_by {
        let _ = write!(
            said,
            "\n\n`{by}` outranks the saved theme, so it decides the theme the next time servo starts."
        );
    }
    Ok(said)
}

/// Why a theme that is listed with an error is refused.
fn unusable(name: &str, error: &str) -> String {
    format!("The theme `{name}` cannot be used: {error}")
}

/// The theme `name` names, or the words for why it cannot be used.
fn usable(
    manager: &dyn SessionManager,
    list: &ThemeList,
    name: &str,
) -> std::result::Result<Theme, String> {
    let Some(entry) = list.entries.iter().find(|entry| entry.name == name) else {
        let names: Vec<String> = list
            .entries
            .iter()
            .map(|entry| format!("`{}`", entry.name))
            .collect();
        return Err(format!(
            "No theme is named `{name}`. The themes are {}",
            names.join(", ")
        ));
    };
    if let Some(error) = &entry.error {
        return Err(unusable(name, error));
    }
    manager
        .theme(name)
        .map_err(|error| format!("The theme `{name}` could not be loaded: {error}"))
}

/// `/quit`: leave, closing the session the way a finished turn does.
struct Quit;

#[async_trait]
impl SlashCommand for Quit {
    fn name(&self) -> &str {
        "quit"
    }

    fn aliases(&self) -> &[&str] {
        &["exit", "q"]
    }

    fn summary(&self) -> &str {
        "Leave the surface"
    }

    fn details(&self) -> &str {
        "The session is closed the way a finished turn closes it, so resuming it later \
         picks up where this surface left off."
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.quit();
        Ok(())
    }
}

/// What a session or a listing wanted said before it is shown, as the warnings
/// they are. They are bare text, so printing them as Markdown would show them in
/// the plain voice of a command's output instead of the surface's own.
fn say_warnings(services: &dyn FrontendServices, warnings: &[String]) {
    for warning in warnings {
        services.warn(warning);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use futures::StreamExt as _;
    use servo_agent_sdk::{
        ChildSpec, EndReason, EventStream, ModelInfo, SessionManager, Spawned, StatusContribution,
        TurnOutcome,
    };
    use servo_agent_sdk::{SessionId, SessionMeta, SessionSnapshot, TurnId, TurnReason};

    use super::*;
    use crate::surface::named;
    use servo_agent_sdk::{ApprovalPolicy, Capabilities, Escalation};

    /// A session that is either mid-turn forever or idle the moment it is asked,
    /// and that records the model each switch asked for.
    ///
    /// Busy is "`wait_idle` is pending", which is the question `running` asks and
    /// the one a startup hook turn answers the same way: the turn has started as
    /// far as the session is concerned, whether or not `turn.started` is logged.
    #[derive(Debug)]
    struct Fake {
        busy: bool,
        current: Option<(String, String)>,
        refuse: bool,
        switches: Mutex<Vec<String>>,
        posture: Option<servo_agent_sdk::SandboxPosture>,
        reload_error: bool,
        reasoning: Mutex<ReasoningInfo>,
        refuse_reasoning: bool,
        efforts: Mutex<Vec<Option<String>>>,
        /// Whether a turn has finished, which is what a fork needs.
        finished: bool,
        /// The names the session was given.
        renames: Mutex<Vec<String>>,
        /// What the session says its system prompt is.
        prompt: Option<PromptReport>,
        /// What the session says it has committed.
        inspection: Option<Inspection>,
    }

    impl Fake {
        fn ready() -> Arc<Self> {
            Arc::new(Self {
                busy: false,
                current: None,
                refuse: false,
                switches: Mutex::new(Vec::new()),
                posture: None,
                reload_error: false,
                reasoning: Mutex::new(ReasoningInfo::default()),
                refuse_reasoning: false,
                efforts: Mutex::new(Vec::new()),
                finished: false,
                renames: Mutex::new(Vec::new()),
                prompt: None,
                inspection: None,
            })
        }

        /// An idle session that would ask a model and has sent no turn yet,
        /// which is what `/model` with nothing after it reports.
        fn showing(provider: &str, model: &str) -> Arc<Self> {
            Arc::new(Self {
                busy: false,
                current: Some((provider.to_owned(), model.to_owned())),
                refuse: false,
                switches: Mutex::new(Vec::new()),
                posture: None,
                reload_error: false,
                reasoning: Mutex::new(ReasoningInfo::default()),
                refuse_reasoning: false,
                efforts: Mutex::new(Vec::new()),
                finished: false,
                renames: Mutex::new(Vec::new()),
                prompt: None,
                inspection: None,
            })
        }

        /// An idle session with a turn behind it, so there is something to fork.
        fn worked() -> Arc<Self> {
            Arc::new(Self {
                busy: false,
                current: None,
                refuse: false,
                switches: Mutex::new(Vec::new()),
                posture: None,
                reload_error: false,
                reasoning: Mutex::new(ReasoningInfo::default()),
                refuse_reasoning: false,
                efforts: Mutex::new(Vec::new()),
                finished: true,
                renames: Mutex::new(Vec::new()),
                prompt: None,
                inspection: None,
            })
        }

        fn mid_turn() -> Arc<Self> {
            Arc::new(Self {
                busy: true,
                current: None,
                refuse: false,
                switches: Mutex::new(Vec::new()),
                posture: None,
                reload_error: false,
                reasoning: Mutex::new(ReasoningInfo::default()),
                refuse_reasoning: false,
                efforts: Mutex::new(Vec::new()),
                finished: false,
                renames: Mutex::new(Vec::new()),
                prompt: None,
                inspection: None,
            })
        }

        /// A session that will not take a model, for a reason that is nothing to
        /// do with the name it was given.
        fn refusing() -> Arc<Self> {
            Arc::new(Self {
                busy: false,
                current: None,
                refuse: true,
                switches: Mutex::new(Vec::new()),
                posture: None,
                reload_error: false,
                reasoning: Mutex::new(ReasoningInfo::default()),
                refuse_reasoning: false,
                efforts: Mutex::new(Vec::new()),
                finished: false,
                renames: Mutex::new(Vec::new()),
                prompt: None,
                inspection: None,
            })
        }

        fn postured(posture: servo_agent_sdk::SandboxPosture) -> Arc<Self> {
            let mut session = Self::ready();
            Arc::get_mut(&mut session).expect("unique fake").posture = Some(posture);
            session
        }

        fn reload_failing() -> Arc<Self> {
            let session = Self::ready();
            let mut session = Arc::try_unwrap(session).expect("unique fake");
            session.reload_error = true;
            Arc::new(session)
        }

        /// An idle session whose model offers `supported` and asks for `effort`
        /// when one is given.
        fn effort(effort: Option<&str>, supported: &[&str]) -> Arc<Self> {
            Arc::new(Self {
                busy: false,
                current: None,
                refuse: false,
                switches: Mutex::new(Vec::new()),
                posture: None,
                reasoning: Mutex::new(ReasoningInfo {
                    effort: effort.map(str::to_owned),
                    supported: supported.iter().map(|level| (*level).to_owned()).collect(),
                }),
                refuse_reasoning: false,
                efforts: Mutex::new(Vec::new()),
                finished: false,
                renames: Mutex::new(Vec::new()),
                prompt: None,
                inspection: None,
                reload_error: false,
            })
        }

        /// A session that says its system prompt is `report`.
        fn prompting(report: PromptReport) -> Arc<Self> {
            let mut fake = Self::ready();
            let this = Arc::get_mut(&mut fake).expect("the session is not shared yet");
            this.prompt = Some(report);
            fake
        }

        /// A session that says it has committed what `inspection` holds.
        fn inspecting(inspection: Inspection) -> Arc<Self> {
            let mut fake = Self::ready();
            let this = Arc::get_mut(&mut fake).expect("the session is not shared yet");
            this.inspection = Some(inspection);
            fake
        }

        /// A session whose log will not take `reasoning.changed`.
        fn refusing_effort(supported: &[&str]) -> Arc<Self> {
            let mut fake = Self::effort(None, supported);
            let this = Arc::get_mut(&mut fake).expect("the session is not shared yet");
            this.refuse_reasoning = true;
            fake
        }

        fn switches(&self) -> Vec<String> {
            self.switches
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn efforts(&self) -> Vec<Option<String>> {
            self.efforts
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn renames(&self) -> Vec<String> {
            self.renames
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }
    }

    #[async_trait]
    impl SessionHandle for Fake {
        fn id(&self) -> SessionId {
            SessionId::new("fake")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("this session starts no children".into()))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Other("this session takes no tasks".into()))
        }

        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Other("this session takes no input".into()))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Ok(futures::stream::empty().boxed())
        }

        fn sandbox(&self) -> Option<servo_agent_sdk::SandboxPosture> {
            self.posture.clone()
        }

        async fn system_prompt(&self) -> Result<PromptReport> {
            self.prompt.clone().ok_or_else(|| {
                Error::Other("the session has not published its system prompt".into())
            })
        }

        async fn inspect(&self) -> Result<Inspection> {
            self.inspection
                .clone()
                .ok_or_else(|| Error::Other("this session cannot be inspected".into()))
        }

        // A session that will not take a model is one whose log will not take a
        // record, so it refuses a name for the same reason.
        async fn rename(&self, title: &str) -> Result<()> {
            if self.refuse {
                return Err(Error::Other("the session log could not be written".into()));
            }
            self.renames
                .lock()
                .expect("the record is not poisoned")
                .push(title.to_owned());
            Ok(())
        }

        fn model(&self) -> String {
            self.current
                .as_ref()
                .map_or_else(String::new, |(provider, model)| {
                    format!("{provider}/{model}")
                })
        }

        // A session that has been opened and has not sent a turn, which is the
        // state every surface opens in: it has committed no `session.created`
        // yet, so the log names no model. What it would ask is still a fact.
        async fn snapshot(&self) -> Result<SessionSnapshot> {
            let mut snapshot = SessionSnapshot::default();
            if self.finished {
                snapshot.turns.push(servo_agent_sdk::TurnRecord {
                    turn_id: TurnId::new("turn_1"),
                    reason: Some(TurnReason::Completed),
                });
            }
            Ok(snapshot)
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            if self.busy {
                return std::future::pending().await;
            }
            Ok(TurnOutcome::new(
                TurnId::new("turn"),
                TurnReason::Completed,
                "",
            ))
        }

        fn reasoning(&self) -> ReasoningInfo {
            self.reasoning
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        async fn set_reasoning(&self, effort: Option<&str>) -> Result<ReasoningInfo> {
            let mut info = self.reasoning.lock().expect("the record is not poisoned");
            self.efforts
                .lock()
                .expect("the record is not poisoned")
                .push(effort.map(str::to_owned));
            if self.refuse_reasoning {
                return Err(Error::Other("the log refused `reasoning.changed`".into()));
            }
            if let Some(level) = effort {
                if !info.supported.iter().any(|supported| supported == level) {
                    return Err(Error::Invalid(format!(
                        "`{level}` is not a reasoning effort this model supports"
                    )));
                }
                info.effort = Some(level.to_owned());
            } else {
                info.effort = None;
            }
            Ok(info.clone())
        }

        async fn set_model(&self, spec: &str) -> Result<ModelInfo> {
            self.switches
                .lock()
                .expect("the record is not poisoned")
                .push(spec.to_owned());
            if self.refuse {
                return Err(Error::Other("the log refused `model.changed`".into()));
            }
            Ok(ModelInfo {
                provider: "fake".into(),
                model: spec.to_owned(),
                api: "fake".into(),
            })
        }

        async fn reload(&self) -> Result<ReloadReport> {
            if self.reload_error {
                return Err(Error::Other("the config could not be read".into()));
            }
            let hash = "a".repeat(64);
            Ok(ReloadReport {
                system_prompt_sha256: servo_agent_sdk::Sha256Hex::new(hash.clone()),
                system_prompt_blob: servo_agent_sdk::BlobRef::new(format!("sha256:{hash}")),
                plugins: vec![servo_agent_sdk::PluginRef {
                    id: "core".into(),
                    version: "1.0.0".into(),
                }],
                slash_commands: builtins(),
                prompt_adornments: Vec::new(),
                statuses: vec![Arc::new(LiveStatus)],
                warnings: vec!["the sandbox executor changed from `macos` to `none`".into()],
            })
        }
    }

    /// A manager nothing here reaches: `/model` with a name asks the session.
    struct NoManager;

    #[async_trait]
    impl SessionManager for NoManager {
        async fn create(&self, _opts: CreateOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn resume(&self, _opts: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager resumes nothing".into()))
        }

        async fn list(&self, _filter: ListFilter) -> Result<servo_agent_sdk::Listing> {
            Ok(servo_agent_sdk::Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
            Ok(())
        }
    }

    /// A manager that hands back what a test told it to, and remembers what it
    /// was asked for: which directory a session was started in, and which one was
    /// asked to come back.
    struct Manager {
        opened: Mutex<Option<Answer>>,
        listing: Mutex<servo_agent_sdk::Listing>,
        created: Mutex<Vec<CreateOpts>>,
        resumed: Mutex<Vec<ResumeTarget>>,
        models: Vec<String>,
        forked: Mutex<Vec<ForkOpts>>,
        /// What a fork answers with when it fails; `None` forks.
        fork_fails: Option<String>,
    }

    /// What a manager's next call hands back.
    enum Answer {
        Opens(Arc<dyn SessionHandle>, Vec<String>),
        Fails(Error),
    }

    impl Manager {
        /// A manager that opens the session `Fake` stands for, saying `warnings`
        /// about it on the way.
        fn opening(warnings: &[&str]) -> Self {
            Self {
                opened: Mutex::new(Some(Answer::Opens(
                    Fake::ready(),
                    warnings.iter().map(|said| (*said).to_owned()).collect(),
                ))),
                ..Self::empty()
            }
        }

        /// A manager whose every call fails the same way.
        fn failing(error: Error) -> Self {
            Self {
                opened: Mutex::new(Some(Answer::Fails(error))),
                ..Self::empty()
            }
        }

        /// A manager that has `entries` stored in this directory.
        fn listing(entries: Vec<SessionMeta>, warnings: &[&str]) -> Self {
            Self {
                opened: Mutex::new(Some(Answer::Opens(Fake::ready(), Vec::new()))),
                listing: Mutex::new(servo_agent_sdk::Listing {
                    entries,
                    warnings: warnings.iter().map(|said| (*said).to_owned()).collect(),
                }),
                ..Self::empty()
            }
        }

        /// A manager with nothing stored, nothing to offer, and no session it
        /// will open.
        fn empty() -> Self {
            Self {
                opened: Mutex::new(Some(Answer::Fails(Error::Other(
                    "this manager opens nothing".into(),
                )))),
                listing: Mutex::new(servo_agent_sdk::Listing::default()),
                created: Mutex::new(Vec::new()),
                resumed: Mutex::new(Vec::new()),
                models: Vec::new(),
                forked: Mutex::new(Vec::new()),
                fork_fails: None,
            }
        }

        fn forked(&self) -> Vec<ForkOpts> {
            self.forked
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn created(&self) -> Vec<CreateOpts> {
            self.created
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn resumed(&self) -> Vec<ResumeTarget> {
            self.resumed
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        /// Take the answer this manager was built with, which is spent by the
        /// first call that asks for it.
        fn answer(&self) -> Result<servo_agent_sdk::Opened> {
            match self
                .opened
                .lock()
                .expect("the record is not poisoned")
                .take()
            {
                Some(Answer::Opens(session, warnings)) => {
                    Ok(servo_agent_sdk::Opened { session, warnings })
                }
                Some(Answer::Fails(error)) => Err(error),
                None => Err(Error::Other("this manager was asked twice".into())),
            }
        }
    }

    #[async_trait]
    impl SessionManager for Manager {
        async fn create(&self, opts: CreateOpts) -> Result<servo_agent_sdk::Opened> {
            self.created
                .lock()
                .expect("the record is not poisoned")
                .push(opts);
            self.answer()
        }

        async fn resume(&self, opts: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
            self.resumed
                .lock()
                .expect("the record is not poisoned")
                .push(opts.target);
            self.answer()
        }

        async fn list(&self, _filter: ListFilter) -> Result<servo_agent_sdk::Listing> {
            let listing = self.listing.lock().expect("the record is not poisoned");
            Ok(servo_agent_sdk::Listing {
                entries: listing.entries.clone(),
                warnings: listing.warnings.clone(),
            })
        }

        fn models(&self) -> Vec<String> {
            self.models.clone()
        }

        async fn fork(&self, opts: ForkOpts) -> Result<servo_agent_sdk::Forked> {
            self.forked
                .lock()
                .expect("the record is not poisoned")
                .push(opts.clone());
            if let Some(error) = &self.fork_fails {
                return Err(Error::Other(error.clone()));
            }
            Ok(servo_agent_sdk::Forked {
                id: SessionId::new("forked"),
                from: servo_agent_sdk::ForkedFrom {
                    session_id: SessionId::new(opts.source),
                    turn: opts.turn.unwrap_or(2),
                    seq: 9,
                },
                reason: if opts.turn == Some(1) {
                    TurnReason::Interrupted
                } else {
                    TurnReason::Completed
                },
            })
        }

        async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
            Ok(())
        }
    }

    /// One stored session, as the list sees it.
    fn meta(id: &str, title: Option<&str>) -> SessionMeta {
        SessionMeta {
            id: SessionId::new(id),
            cwd: "/work".to_owned(),
            title: title.map(ToOwned::to_owned),
            created_at: "1970-01-01T00:00:00.000Z".to_owned(),
            updated_at: "1970-01-01T00:00:00.000Z".to_owned(),
            model: "a/model".to_owned(),
            provider: "a".to_owned(),
            api: "test".to_owned(),
            parent_id: None,
            depth: 0,
            forked_from: None,
            status: servo_agent_sdk::SessionStatus::Idle,
            servo_version: "0.1.0".to_owned(),
        }
    }

    /// A surface that only remembers what it was told.
    struct Said {
        manager: Arc<dyn SessionManager>,
        pick: Option<usize>,
        said: Mutex<Vec<String>>,
        warned: Mutex<Vec<String>>,
        asked: Mutex<Vec<Vec<PickItem>>>,
        switched: Mutex<Vec<String>>,
        quit: Mutex<bool>,
        replaced: Mutex<Option<Vec<Arc<dyn SlashCommand>>>>,
        replaced_statuses: Mutex<Option<Vec<Arc<dyn StatusContribution>>>>,
        /// What the commands asked to be shown as a page.
        pages: Mutex<Vec<Page>>,
        /// Whether the surface can show a page.
        paging: bool,
    }

    impl Said {
        fn new() -> Self {
            Self::over(Arc::new(NoManager))
        }

        fn over(manager: Arc<dyn SessionManager>) -> Self {
            Self {
                manager,
                pick: None,
                said: Mutex::new(Vec::new()),
                warned: Mutex::new(Vec::new()),
                asked: Mutex::new(Vec::new()),
                switched: Mutex::new(Vec::new()),
                quit: Mutex::new(false),
                replaced: Mutex::new(None),
                replaced_statuses: Mutex::new(None),
                pages: Mutex::new(Vec::new()),
                paging: true,
            }
        }

        /// The same surface, with nowhere to show a page.
        fn without_pages(mut self) -> Self {
            self.paging = false;
            self
        }

        fn pages(&self) -> Vec<Page> {
            self.pages
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        /// The same surface, with the person taking row `at` of whatever it is
        /// asked to choose between.
        fn picking(mut self, at: usize) -> Self {
            self.pick = Some(at);
            self
        }

        fn said(&self) -> Vec<String> {
            self.said
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn warned(&self) -> Vec<String> {
            self.warned
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn asked(&self) -> Vec<Vec<PickItem>> {
            self.asked
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn switched(&self) -> Vec<String> {
            self.switched
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn quit(&self) -> bool {
            *self.quit.lock().expect("the record is not poisoned")
        }

        fn replaced(&self) -> Option<Vec<Arc<dyn SlashCommand>>> {
            self.replaced
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn replaced_statuses(&self) -> Option<Vec<Arc<dyn StatusContribution>>> {
            self.replaced_statuses
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }
    }

    #[async_trait]
    impl FrontendServices for Said {
        fn print(&self, markdown: &str) {
            self.said
                .lock()
                .expect("the record is not poisoned")
                .push(markdown.to_owned());
        }

        fn warn(&self, message: &str) {
            self.warned
                .lock()
                .expect("the record is not poisoned")
                .push(message.to_owned());
        }

        async fn ask(&self, _question: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
            self.asked
                .lock()
                .expect("the record is not poisoned")
                .push(items);
            Ok(self.pick)
        }

        async fn page(&self, page: Page) -> Result<()> {
            if !self.paging {
                return Err(Error::Invalid("this surface cannot show a page".into()));
            }
            self.pages
                .lock()
                .expect("the record is not poisoned")
                .push(page);
            Ok(())
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            self.manager.clone()
        }

        async fn switch_to(&self, session: Arc<dyn SessionHandle>) -> Result<()> {
            self.switched
                .lock()
                .expect("the record is not poisoned")
                .push(session.id().to_string());
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            crate::surface::listed(&builtins())
        }

        fn replace_slash_commands(&self, commands: Vec<Arc<dyn SlashCommand>>) {
            *self.replaced.lock().expect("the record is not poisoned") = Some(commands);
        }

        fn replace_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
            *self
                .replaced_statuses
                .lock()
                .expect("the record is not poisoned") = Some(statuses);
        }

        fn quit(&self) {
            *self.quit.lock().expect("the record is not poisoned") = true;
        }
    }

    fn prompt_report() -> PromptReport {
        let mut report = PromptReport::default();
        report.text = "You are servo.\n\nCommands:\n- bash".to_owned();
        report.contributions = vec![
            PromptSize::new("core.base", 376, 94),
            PromptSize::new("skills.index", 1_200, 300),
        ];
        report.tools = vec![PromptSize::new("bash", 600, 150)];
        report.total_tokens = 394;
        report.base_tokens = 94;
        report.base_budget_tokens = 100;
        report.system_prompt_warn_limit = 4_000;
        report
    }

    /// The page opens on the size and where it comes from, and the prompt itself
    /// follows exactly as the model reads it.
    #[test]
    fn the_prompt_page_says_what_it_costs_before_it_says_what_it_is() {
        assert_eq!(
            prompt_page(&prompt_report()),
            "Prompt  ~394 tokens · base ~94 of 100 · warning limit 4000\n\
             \n\
             Contributions\n\
             \x20 core.base         376 B       ~94 tok\n\
             \x20 skills.index     1200 B      ~300 tok\n\
             \n\
             Tools\n\
             \x20 bash              600 B      ~150 tok\n\
             \n\
             The prompt, exactly as the model reads it\n\
             \n\
             You are servo.\n\
             \n\
             Commands:\n\
             - bash"
        );
    }

    /// A prompt over its limit says so under the size, as startup does, and a
    /// session with no tools says that rather than listing nothing.
    #[test]
    fn the_prompt_page_carries_the_warning_and_says_when_there_are_no_tools() {
        let mut report = prompt_report();
        report.warning = Some("system prompt is about 394 tokens, over the limit".to_owned());
        report.tools.clear();
        let page = prompt_page(&report);
        assert!(
            page.contains(
                "warning limit 4000\nWarning: system prompt is about 394 tokens, over the limit\n\nContributions"
            ),
            "{page}"
        );
        assert!(
            page.contains("Tools\n  None: this session sends the prompt alone\n"),
            "{page}"
        );
    }

    /// An id longer than the column widens it for every row of both tables, so the
    /// numbers stay in their columns.
    #[test]
    fn a_long_contribution_id_widens_the_column_for_every_row() {
        let mut report = prompt_report();
        report.contributions = vec![
            PromptSize::new("plugin.a-very-long-contribution-id", 8, 2),
            PromptSize::new("core.base", 376, 94),
        ];
        let page = prompt_page(&report);
        let columns: Vec<usize> = page
            .lines()
            .filter(|line| line.ends_with(" tok"))
            .map(|line| line.find(" B ").expect("a size column"))
            .collect();
        assert_eq!(columns.len(), 3, "{page}");
        assert!(columns.windows(2).all(|pair| pair[0] == pair[1]), "{page}");
    }

    /// `/system-prompt` opens the session's prompt as a page and prints nothing to
    /// the conversation.
    #[tokio::test]
    async fn system_prompt_opens_the_sessions_prompt_as_a_page() {
        let said = Said::new();
        let session = Fake::prompting(prompt_report());
        SystemPrompt
            .run("", &said, session)
            .await
            .expect("the prompt is shown");
        let pages = said.pages();
        assert_eq!(pages.len(), 1);
        assert_eq!(
            pages[0],
            Page::text("System prompt", prompt_page(&prompt_report()))
        );
        assert!(said.said().is_empty(), "the conversation is left alone");
    }

    /// A session that cannot say its prompt is a command that fails with the
    /// session's reason, and shows no page.
    #[tokio::test]
    async fn system_prompt_fails_with_the_sessions_reason_when_it_has_none() {
        let said = Said::new();
        let error = SystemPrompt
            .run("", &said, Fake::ready())
            .await
            .expect_err("the session has no prompt to show");
        assert!(error.to_string().contains("system prompt"), "{error}");
        assert!(said.pages().is_empty());
    }

    /// A surface with nowhere to show a page refuses, and the person is told so
    /// rather than shown nothing.
    #[tokio::test]
    async fn system_prompt_fails_on_a_surface_that_cannot_show_a_page() {
        let said = Said::new().without_pages();
        let error = SystemPrompt
            .run("", &said, Fake::prompting(prompt_report()))
            .await
            .expect_err("the surface has no page");
        assert!(error.to_string().contains("cannot show a page"), "{error}");
    }

    fn inspection() -> Inspection {
        use servo_agent_sdk::{MsgId, StoredRecord};
        let mut said = InspectedMessage::new(MsgId::from("msg_1"), "user", 1, "user.message");
        said.tokens = 3;
        said.records = vec![StoredRecord::new(
            1,
            "user.message",
            Some(r#"{"seq":1,"type":"user.message"}"#.into()),
        )];
        let mut ran = InspectedMessage::new(MsgId::from("msg_2"), "assistant", 3, "model.response");
        ran.tokens = 1_250;
        ran.commands = vec!["ls -la".to_owned(), "cargo test".to_owned()];
        ran.records = vec![
            StoredRecord::new(3, "model.response", Some(r#"{"seq":3}"#.into())),
            StoredRecord::new(4, "tool.started", None),
        ];
        let mut one = InspectedMessage::new(MsgId::from("msg_3"), "assistant", 9, "model.response");
        one.commands = vec!["git status".to_owned()];
        one.records = vec![StoredRecord::new(9, "model.response", None)];
        let mut inspection = Inspection::default();
        inspection.messages = vec![said, ran, one];
        inspection
    }

    /// A row is a message at a glance: its id, who said it, what it cost, the record it
    /// came from, and what it ran, with the count when it ran more than one thing.
    #[test]
    fn the_inspection_page_is_a_row_per_message() {
        let page = inspection_page(&inspection());
        assert_eq!(page.title, "Session · 3 messages");
        let servo_agent_sdk::PageContent::Table { columns, rows } = page.content else {
            panic!("the inspection is a table");
        };
        assert_eq!(columns, ["Message", "Role", "Tokens", "Record", "Commands"]);
        let cells: Vec<&[String]> = rows.iter().map(|row| row.cells.as_slice()).collect();
        assert_eq!(cells[0], ["msg_1", "user", "~3", "seq 1 user.message", "-"]);
        assert_eq!(
            cells[1],
            [
                "msg_2",
                "assistant",
                "~1250",
                "seq 3 model.response",
                "2 · ls -la"
            ]
        );
        assert_eq!(cells[2][4], "git status");
    }

    /// Opening a row shows every record about it in log order, each exactly as the log
    /// stores it, and a record the log had no line for says so where its line would be.
    #[test]
    fn a_rows_detail_is_its_records_as_stored_and_names_the_ones_the_log_lacks() {
        let page = inspection_page(&inspection());
        let servo_agent_sdk::PageContent::Table { rows, .. } = page.content else {
            panic!("the inspection is a table");
        };
        let text =
            |detail: Option<&servo_agent_sdk::PageDetail>| detail.map(|d| d.text().into_owned());
        assert_eq!(
            text(rows[0].detail.as_ref()).as_deref(),
            Some("seq 1  user.message\n{\"seq\":1,\"type\":\"user.message\"}")
        );
        assert_eq!(
            text(rows[1].detail.as_ref()).as_deref(),
            Some(
                "seq 3  model.response\n{\"seq\":3}\n\nseq 4  tool.started: not in the log on disk"
            )
        );
    }

    /// A problem with the log is on the page's edge and at the top of every detail, so the
    /// missing lines are not mistaken for lines that were never written.
    #[test]
    fn a_log_that_could_not_be_read_says_why_above_the_records() {
        let mut unread = inspection();
        unread.unread = Some("this session keeps no log on disk".to_owned());
        let page = inspection_page(&unread);
        assert_eq!(page.title, "Session · 3 messages · log problem");
        let servo_agent_sdk::PageContent::Table { rows, .. } = page.content else {
            panic!("the inspection is a table");
        };
        for row in &rows {
            let detail = row.detail.as_ref().expect("a detail").text();
            assert!(
                detail
                    .starts_with("Problem with the log: this session keeps no log on disk\n\nseq "),
                "{detail}"
            );
        }
    }

    /// One message is a message, not "1 messages".
    #[test]
    fn the_title_counts_one_message_in_the_singular() {
        let mut one = inspection();
        one.messages.truncate(1);
        assert_eq!(inspection_page(&one).title, "Session · 1 message");
    }

    /// `/inspect` opens the session's messages as a page and prints nothing.
    #[tokio::test]
    async fn inspect_opens_the_sessions_messages_as_a_page() {
        let said = Said::new();
        Inspect
            .run("", &said, Fake::inspecting(inspection()))
            .await
            .expect("the session is inspected");
        let [shown] = said.pages().try_into().expect("one page");
        let expected = inspection_page(&inspection());
        assert_eq!(shown.title, expected.title);
        let (
            servo_agent_sdk::PageContent::Table {
                columns: got_columns,
                rows: got_rows,
            },
            servo_agent_sdk::PageContent::Table { columns, rows },
        ) = (&shown.content, &expected.content)
        else {
            panic!("the inspection is a table");
        };
        assert_eq!(got_columns, columns);
        let cells = |rows: &[servo_agent_sdk::PageRow]| {
            rows.iter().map(|row| row.cells.clone()).collect::<Vec<_>>()
        };
        assert_eq!(cells(got_rows), cells(rows));
        let detail =
            |row: &servo_agent_sdk::PageRow| row.detail.as_ref().map(|d| d.text().into_owned());
        assert_eq!(
            got_rows.iter().map(detail).collect::<Vec<_>>(),
            rows.iter().map(detail).collect::<Vec<_>>()
        );
        assert!(said.said().is_empty(), "the conversation is left alone");
    }

    /// A session with nothing committed has nothing to look through: the person is told
    /// so in the conversation and no empty page is opened over it.
    #[tokio::test]
    async fn inspect_says_so_when_there_is_nothing_to_look_through() {
        let said = Said::new();
        Inspect
            .run("", &said, Fake::inspecting(Inspection::default()))
            .await
            .expect("an empty session is not a failure");
        assert!(said.pages().is_empty());
        assert_eq!(said.said(), ["This session has no messages yet"]);
    }

    /// A session that cannot be inspected is a command that fails with the session's
    /// reason, and a surface with no pages fails with its own.
    #[tokio::test]
    async fn inspect_fails_with_the_reason_of_whatever_cannot_do_it() {
        let said = Said::new();
        let error = Inspect
            .run("", &said, Fake::ready())
            .await
            .expect_err("the session cannot be inspected");
        assert!(error.to_string().contains("cannot be inspected"), "{error}");
        assert!(said.pages().is_empty());

        let bare = Said::new().without_pages();
        let error = Inspect
            .run("", &bare, Fake::inspecting(inspection()))
            .await
            .expect_err("the surface has no page");
        assert!(error.to_string().contains("cannot show a page"), "{error}");
    }

    /// Every spelling this surface contributes is listed, so `/help` and the
    /// routing are one list read twice — and what can be typed can be asked about.
    #[test]
    fn what_help_lists_is_what_can_be_asked_for() {
        let docs = crate::surface::listed(&builtins());
        let said = listing(docs.clone(), None);
        for doc in &docs {
            assert!(
                said.contains(&format!("`{}`", cell(&doc.spelled()))),
                "{} is not listed: {said}",
                doc.spelled()
            );
            assert!(
                !explained(&docs, &doc.name).contains("There is no command"),
                "/{} explains itself",
                doc.name
            );
            for alias in &doc.aliases {
                assert!(
                    said.contains(&format!("`/{alias}`")),
                    "`/{alias}` is not listed: {said}"
                );
                assert_eq!(
                    explained(&docs, alias),
                    explained(&docs, &doc.name),
                    "`/{alias}` is another way to say /{}",
                    doc.name
                );
            }
        }
    }

    /// An alias is a spelling of its command, not a command of its own: it is named
    /// once, at the end of that command's description, and never counted as a row.
    #[test]
    fn an_alias_is_named_at_the_end_of_its_commands_line() {
        let commands = builtins();
        let said = listing(crate::surface::listed(&commands), None);
        let quit = said
            .lines()
            .find(|line| line.contains("`/quit`"))
            .expect("the surface can be left");
        assert!(
            quit.ends_with("| Leave the surface (alias: `/exit`, `/q`) |"),
            "the alias comes last: {quit}"
        );
        assert_eq!(
            said.lines().filter(|line| line.contains("`/exit`")).count(),
            1,
            "one line names `/exit`: {said}"
        );
        assert_eq!(
            said.split_once("\n**Shortcuts**\n\n")
                .expect("a shortcuts section")
                .0
                .lines()
                .filter(|line| line.starts_with("| `"))
                .count(),
            commands.len(),
            "one row per command: {said}"
        );
    }

    /// `/help` is a table with no headers: two columns, a gap between them, and
    /// nothing above the first command. The first column is the command as it is
    /// typed, arguments included, so the list says what each one takes.
    #[test]
    fn help_is_a_table_without_headers() {
        let commands = builtins();
        let said = listing(crate::surface::listed(&commands), None);
        let rows: Vec<&str> = said
            .lines()
            .skip_while(|line| *line != "| | |")
            .take(3)
            .collect();
        assert_eq!(rows[0], "| | |", "the header row is empty: {said}");
        assert_eq!(rows[1], "| - | - |", "the delimiter says it is a table");
        assert!(rows[2].starts_with("| `/new` | "), "{:?}", rows[2]);
        assert!(
            said.starts_with("**Slash Commands**\n\n| | |\n| - | - |\n"),
            "{said}"
        );
        assert!(
            said.lines()
                .any(|line| line.starts_with("| `/resume [session-id]` | ")),
            "the row says what the command takes: {said}"
        );
        assert!(
            !said.contains(" — "),
            "a cell is the description, not an em dash: {said}"
        );
        assert!(
            !said.contains("not sent to the model"),
            "the table is the list and nothing after it: {said}"
        );
    }

    /// The listing teaches the common gestures and default keys between the
    /// commands and the skills, as a compact list rather than a table.
    #[test]
    fn help_lists_common_shortcuts_between_commands_and_skills() {
        let mut docs = crate::surface::listed(&builtins());
        docs.push(skill("review", "", "Reviews a pull request"));
        let said = listing(docs, None);
        let commands = said.find("**Slash Commands**").expect("commands");
        let shortcuts = said.find("**Shortcuts**").expect("shortcuts");
        let skills = said.find("**Skills**").expect("skills");
        assert!(commands < shortcuts && shortcuts < skills, "{said}");
        let section = said
            .split_once("\n**Shortcuts**\n\n")
            .expect("a shortcuts section")
            .1
            .split_once("\n**Skills**")
            .expect("skills follow")
            .0;
        assert!(
            !section.contains('|'),
            "shortcuts are not a table: {section}"
        );
        let lines: Vec<&str> = section.lines().map(|line| line.trim_end()).collect();
        assert_eq!(
            lines,
            vec![
                "`@` for file mentions",
                "`!` for shell commands",
                "`/` for commands and skills",
                "`Ctrl+E` to edit the prompt in your editor",
                "`Shift+Enter` to add a line",
                "`Tab` to complete commands and file mentions",
                "`Ctrl+Enter` to queue a message while a turn runs",
                "`Ctrl+O` to expand or collapse the newest output",
                "`Ctrl+C` to interrupt, clear, or leave",
                "`Esc` to close a list, cancel a turn, or dismiss a question",
                "`Up / Down` to recall prompts or move between lines",
                "`Ctrl+End` to follow the newest output",
            ],
            "{section}"
        );
    }

    /// On a terminal the shortcuts flow into columns, and an item too wide for
    /// its column wraps there without turning the section into a table.
    #[test]
    fn help_shortcuts_flow_into_columns_and_wrap_inside_them() {
        let docs = crate::surface::listed(&builtins());
        let wide = listing(docs.clone(), Some(120));
        let wide_section = wide
            .split_once("\n**Shortcuts**\n\n")
            .expect("a shortcuts section")
            .1;
        assert!(!wide_section.contains('|'), "{wide_section}");
        let rows = rendered_rows(&wide, 120 - MARK);
        assert!(
            rows.iter().any(|row| {
                row.contains("for file mentions") && row.contains("to complete commands and file")
            }),
            "wide terminals put shortcuts in columns: {rows:#?}"
        );
        let palette = servo_agent_sdk::palette::Palette::new(
            servo_agent_sdk::palette::Theme::dark(),
            true,
            false,
        );
        let chrome = crate::markdown::Chrome::new(&palette);
        let lines = crate::markdown::render(&wide, 120 - MARK, chrome);
        let row = lines
            .iter()
            .find(|line| {
                let text: String = line
                    .spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect();
                text.contains("for file mentions")
            })
            .expect("the shortcuts row");
        let key = row
            .spans
            .iter()
            .find(|span| span.content.contains('@'))
            .expect("the @ key");
        let mention = row
            .spans
            .iter()
            .find(|span| span.content == "for")
            .unwrap_or_else(|| panic!("no action span: {row:#?}"));
        assert_eq!(
            key.style.fg, chrome.steer.fg,
            "a mention key is the send control blue, not cyan: {row:?}"
        );
        assert_ne!(
            mention.style.fg, chrome.steer.fg,
            "the action stays plain: {row:?}"
        );
        let narrow = listing(docs, Some(40));
        let narrow_section = narrow
            .split_once("\n**Shortcuts**\n\n")
            .expect("a shortcuts section")
            .1;
        assert!(!narrow_section.contains('|'), "{narrow_section}");
        let rows = rendered_rows(&narrow, 40 - MARK);
        assert!(
            rows.iter().any(|row| row.contains("question")),
            "a long shortcut wraps inside its column: {rows:#?}"
        );
        assert!(
            rows.iter().all(|row| list::cells(row) < 40),
            "every shortcut stays inside the terminal: {rows:#?}"
        );
    }

    fn doc(name: &str, usage: &str, summary: &str) -> CommandDoc {
        CommandDoc::new(name, summary).with_usage(usage)
    }

    fn skill(name: &str, usage: &str, summary: &str) -> CommandDoc {
        doc(name, usage, summary).with_kind(Some("Skill".to_owned()))
    }

    fn rendered_rows(said: &str, width: usize) -> Vec<String> {
        let palette = servo_agent_sdk::palette::Palette::new(
            servo_agent_sdk::palette::Theme::dark(),
            true,
            false,
        );
        crate::markdown::render(said, width, crate::markdown::Chrome::new(&palette))
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    /// A `|` in a command's usage is part of the first cell, not the border
    /// between cells: a command can spell its choices with them.
    #[test]
    fn help_keeps_a_pipe_in_usage_inside_its_cell() {
        let said = listing(vec![doc("mode", "[fast | slow]", "Pick how it runs")], None);
        let rows = rendered_rows(&said, 160);
        let row = rows
            .iter()
            .find(|row| row.contains("/mode"))
            .expect("a /mode row");
        assert!(
            row.contains("/mode [fast | slow]"),
            "the usage stays whole in one cell: {rows:#?}"
        );
        assert!(
            row.contains("Pick how it runs"),
            "the summary stays in the other: {rows:#?}"
        );
    }

    /// `/plugin` says it takes a command, and `/help plugin` says which.
    #[test]
    fn help_says_plugin_takes_a_command_and_explains_which() {
        let commands = builtins();
        let docs = crate::surface::listed(&commands);
        let said = listing(docs.clone(), None);
        assert!(
            said.lines()
                .any(|line| line.starts_with("| `/plugin [command]` | ")),
            "{said}"
        );
        assert!(!said.contains("enable <name>"), "{said}");
        let explained = explained(&docs, "plugin");
        assert!(
            explained.starts_with("**`/plugin [command]`**"),
            "{explained}"
        );
        assert!(explained.contains("`enable` and `disable`"), "{explained}");
    }

    /// Every command is one line of the table at any width a description can be
    /// cut to, so a long description gives up its end instead of a second row.
    #[test]
    fn a_long_description_is_cut_to_keep_its_row_on_one_line() {
        let long = "This skill should be used when analyzing, aggregating, summarizing, or plotting data in any format at all";
        let mut docs = crate::surface::listed(&builtins());
        docs.push(skill("analyze-data", "[file]", long));
        docs.push(skill("audit-architecture", "", long));
        for width in [200, 120, 100, 80, 60] {
            let said = listing(docs.clone(), Some(width));
            let rows = rendered_rows(&said, width - MARK);
            // Every row of every command table is one line: a command wrapping
            // onto a second line would be a second row drawn between the same
            // borders. The shortcuts are a list and may wrap.
            let drawn = rows.iter().filter(|row| row.contains('│')).count();
            assert_eq!(drawn, docs.len(), "at {width} cells: {rows:#?}");
            assert!(
                rows.iter().all(|row| list::cells(row) < width),
                "at {width} cells: {rows:#?}"
            );
            let cut = rows
                .iter()
                .find(|row| row.contains("/audit-architecture"))
                .expect("a row for it");
            assert!(cut.contains("This skill"), "at {width}: {cut}");
            assert!(
                !cut.contains("[Skill]"),
                "the table says what they are: {cut}"
            );
        }
        let narrow = listing(docs.clone(), Some(100));
        assert!(
            narrow.contains("…"),
            "a description that does not fit is cut: {narrow}"
        );
        let wide = listing(docs, Some(400));
        assert!(
            wide.contains("in any format at all"),
            "one that fits is whole: {wide}"
        );
    }

    /// Commands of a kind are not mixed in with the ones a build ships: skills follow
    /// every other command in a table of their own at the very bottom under the kind's
    /// name, and the table does not repeat the kind in every description.
    #[test]
    fn commands_of_a_kind_are_listed_in_a_table_of_their_own() {
        let mut docs = crate::surface::listed(&builtins());
        docs.push(skill("review", "[pr]", "Reviews a pull request"));
        docs.push(skill("deploy", "", "Ships it"));
        let said = listing(docs, None);
        let (shipped, rest) = said
            .split_once("\n**Shortcuts**\n\n")
            .unwrap_or_else(|| panic!("a Shortcuts heading splits the tables: {said}"));
        let (shortcuts, skills) = rest
            .split_once("\n**Skills**\n\n")
            .unwrap_or_else(|| panic!("a Skills heading splits the tables: {said}"));
        assert!(shipped.starts_with("**Slash Commands**\n\n"), "{said}");
        assert!(shipped.contains("`/effort [level]`"), "{shipped}");
        assert!(
            shipped.contains("`/quit`"),
            "every listed command comes before the shortcuts: {shipped}"
        );
        assert!(
            !shipped.contains("/review") && !shipped.contains("/deploy"),
            "{shipped}"
        );
        assert!(
            shortcuts.contains("`@` for file mentions"),
            "the shortcuts sit between the commands and skills: {shortcuts}"
        );
        assert!(
            skills.starts_with("| | |\n| - | - |\n| `/review [pr]` | Reviews a pull request |\n| `/deploy` | Ships it |\n"),
            "a table with no headers, in the order they were registered: {skills}"
        );
        assert!(!said.contains("[Skill]"), "{said}");
        assert_eq!(said.matches("**Skills**").count(), 1);
        assert_eq!(said.matches("**Shortcuts**").count(), 1);
        assert_eq!(said.matches("**Slash Commands**").count(), 1);
    }

    /// Each kind gets its own table, in the order the kinds first appear, with
    /// skills last after every other table and the shortcuts, and a build with no
    /// commands of a kind has no heading for it.
    #[test]
    fn every_kind_has_its_own_table_and_an_absent_kind_has_none() {
        let mut docs = vec![doc("quit", "", "Leave")];
        let only = listing(docs.clone(), None);
        let commands = only
            .split_once("\n**Shortcuts**\n\n")
            .expect("an ordinary command has no kind heading")
            .0;
        assert!(commands.starts_with("**Slash Commands**\n\n"), "{only}");
        assert!(
            !commands.contains("**Skills**") && !commands.contains("**Macros**"),
            "no kind, no kind heading: {only}"
        );
        let mut macro_doc = skill("record", "", "Records keys");
        macro_doc.kind = Some("Macro".to_owned());
        docs.push(skill("review", "", "Reviews"));
        docs.push(macro_doc);
        docs.push(skill("deploy", "", "Ships it"));
        let said = listing(docs, None);
        let skills = said.find("**Skills**").expect("a Skills table");
        let macros = said.find("**Macros**").expect("a Macros table");
        let shortcuts = said.find("**Shortcuts**").expect("a Shortcuts table");
        assert!(macros < shortcuts && shortcuts < skills, "{said}");
        let between = &said[macros..skills];
        assert!(
            between.contains("/record"),
            "the macro sits in the table before skills: {said}"
        );
        assert!(
            between.contains("`Ctrl+E` to edit the prompt in your editor"),
            "the shortcuts sit before skills: {said}"
        );
        assert!(
            said[skills..].contains("/review") && said[skills..].contains("/deploy"),
            "{said}"
        );
        assert!(!between.contains("/review"), "{said}");
    }

    /// A usage hint too long for the listing is reduced to `[cmd]`, while
    /// `/help <name>` still spells the command's full usage.
    #[test]
    fn a_long_usage_hint_is_reduced_to_cmd_in_the_listing() {
        let fits = format!("[{}]", "x".repeat(28));
        let wide = format!("[{}]", "x".repeat(29));
        let jobs = doc(
            "jobs",
            "[list | logs <id> [--tail N | --from BYTE] | kill <id>]",
            "List jobs",
        );
        let said = listing(
            vec![
                doc("fits", &fits, "Fits"),
                doc("wide", &wide, "Too long"),
                jobs.clone(),
            ],
            None,
        );
        assert!(
            said.contains(&format!("| `/fits {fits}` | Fits |")),
            "{said}"
        );
        assert!(said.contains("| `/wide [cmd]` | Too long |"), "{said}");
        assert!(said.contains("| `/jobs [cmd]` | List jobs |"), "{said}");
        let full = explained(&[jobs], "jobs");
        assert!(
            full.starts_with("**`/jobs [list | logs <id> [--tail N | --from BYTE] | kill <id>]`**"),
            "{full}"
        );
    }

    /// Each table is cut to the room its own first column leaves: a long name in
    /// one does not take room from the other's descriptions.
    #[test]
    fn each_table_is_measured_on_its_own() {
        let said = listing(
            vec![
                doc(
                    "quit",
                    "",
                    "Leave the surface and all of the things in it for good",
                ),
                skill(
                    "a-skill-with-a-very-long-name-indeed",
                    "",
                    "Leave the surface and all of the things in it for good",
                ),
            ],
            Some(75),
        );
        let row = |name: &str| {
            said.lines()
                .find(|line| line.contains(name))
                .expect("a row")
                .to_owned()
        };
        assert!(
            row("/quit").contains("for good"),
            "the short table has room: {said}"
        );
        assert!(
            row("a-skill-with").contains('…'),
            "the long one is cut: {said}"
        );
    }

    /// A command's alias note is kept whole while the description can be cut to
    /// make room for it, and given up before the row wraps when it cannot.
    #[test]
    fn a_cut_keeps_the_alias_note_until_it_would_leave_nothing_to_read() {
        let mut quit = doc(
            "quit",
            "",
            "Leave the surface and all of the things in it for good",
        );
        quit.aliases = vec!["exit".to_owned(), "q".to_owned()];
        let kept = listing(vec![quit.clone()], Some(60));
        assert!(
            kept.lines()
                .any(|line| line.contains("…") && line.ends_with("(alias: `/exit`, `/q`) |")),
            "{kept}"
        );
        let dropped = listing(vec![quit.clone()], Some(40));
        let row = dropped
            .lines()
            .find(|line| line.contains("`/quit`"))
            .expect("a /quit row");
        assert!(row.contains('…') && !row.contains("alias"), "{dropped}");
        let command_table = dropped
            .split_once("\n**Shortcuts**\n\n")
            .expect("the shortcuts follow the commands")
            .0
            .split_once("\n\n")
            .expect("the command table follows its heading")
            .1;
        assert_eq!(
            rendered_rows(command_table, 40 - MARK).len(),
            3,
            "{dropped}"
        );
        let whole = listing(vec![doc("q", "", "Leave")], Some(60));
        assert!(whole.contains("| Leave |"), "{whole}");
    }

    /// With the commands taking nearly the whole width there is nothing to cut a
    /// description to, and the table is left to wrap it.
    #[test]
    fn a_terminal_with_no_room_to_cut_to_cuts_nothing() {
        let docs = vec![doc(
            "quit",
            "",
            "Leave the surface and all of the things in it",
        )];
        let said = listing(docs, Some(18));
        assert!(
            said.contains("Leave the surface and all of the things in it"),
            "{said}"
        );
        let unknown = listing(
            vec![doc(
                "quit",
                "",
                "Leave the surface and all of the things in it",
            )],
            None,
        );
        assert!(!unknown.contains('…'), "{unknown}");
    }

    /// `/help <name>` answers for the name it is given, an alias or a spelling with
    /// the slash still on it, and says so plainly when the name is not one this
    /// build has.
    #[test]
    fn help_of_a_command_is_that_commands_own_answer() {
        let docs = crate::surface::listed(&builtins());
        let said = explained(&docs, "resume");
        assert!(said.starts_with("**`/resume [session-id]`**"), "{said}");
        assert!(
            said.contains("newest first"),
            "the detail says what the list is: {said}"
        );
        assert_eq!(
            explained(&docs, "/resume"),
            said,
            "the slash is the prompt's, not the name's"
        );
        let quit = explained(&docs, "q");
        assert!(
            quit.starts_with("**`/quit`**"),
            "the heading is the name the command is typed by: {quit}"
        );
        assert!(quit.contains("Other spellings: `/exit`, `/q`"), "{quit}");
        assert_eq!(
            explained(&docs, "nope"),
            "There is no command named `/nope`; `/help` lists the ones this build has"
        );
    }

    /// A command with subcommands lists them by their full spellings in its own
    /// help, and a path reaches one directly with or without its slashes.
    #[test]
    fn help_of_a_command_lists_its_subcommands_and_explains_one_by_path() {
        let docs = vec![
            doc(
                "jobs",
                "[list | logs <id> [--tail N | --from BYTE] | kill <id>]",
                "Manage background jobs",
            )
            .with_details("Run jobs in the background.")
            .with_subcommands(vec![
                doc("list", "", "List this session's background jobs"),
                doc(
                    "logs",
                    "<id> [--tail N | --from BYTE]",
                    "Read a background job's log",
                )
                .with_details("Reads the job's log."),
                doc("kill", "<id>", "Stop a background job"),
                doc(
                    "watch",
                    "<id> [--follow | --no-follow] [--interval N]",
                    "Watch a background job",
                ),
            ]),
            doc("mcp", "[command]", "Configure MCP servers").with_subcommands(vec![
                doc("ls", "", "List configured MCP servers").with_aliases(vec!["list".to_owned()]),
                doc("rm", "<name>", "Remove an MCP server")
                    .with_aliases(vec!["remove".to_owned(), "delete".to_owned()]),
            ]),
        ];
        let jobs = explained(&docs, "jobs");
        assert!(
            jobs.starts_with("**`/jobs [list | logs <id> [--tail N | --from BYTE] | kill <id>]`**"),
            "{jobs}"
        );
        assert!(jobs.contains("**Subcommands**"), "{jobs}");
        assert!(
            jobs.contains("| `/jobs list` | List this session's background jobs |"),
            "{jobs}"
        );
        assert!(
            jobs.contains(
                "| `/jobs logs <id> [--tail N \\| --from BYTE]` | Read a background job's log |"
            ),
            "{jobs}"
        );
        assert!(
            jobs.contains("| `/jobs kill <id>` | Stop a background job |"),
            "{jobs}"
        );
        assert!(
            jobs.contains("| `/jobs watch [cmd]` | Watch a background job |"),
            "a hint too long for the column is reduced to [cmd]: {jobs}"
        );

        let logs = explained(&docs, "jobs logs");
        assert!(
            logs.starts_with("**`/jobs logs <id> [--tail N | --from BYTE]`**"),
            "{logs}"
        );
        assert!(logs.contains("Reads the job's log."), "{logs}");
        assert_eq!(
            explained(&docs, "/jobs list"),
            explained(&docs, "jobs list")
        );
        assert_eq!(
            explained(&docs, "/jobs logs"),
            logs,
            "the detail spelling reaches the same subcommand"
        );
        assert_eq!(
            explained(&docs, "\"/jobs logs\""),
            logs,
            "a quoted path reaches it too"
        );
        assert_eq!(
            explained(&docs, "jobs nope"),
            "There is no subcommand named `/jobs nope`; `/help /jobs` lists the ones it has"
        );
    }

    /// A subcommand's aliases are named under their parent, both in its own help
    /// and in its row of the parent's table, and resolve to the canonical name.
    #[test]
    fn help_resolves_subcommand_aliases_under_their_parent() {
        let docs = vec![
            doc("mcp", "[command]", "Configure MCP servers").with_subcommands(vec![
                doc("ls", "", "List configured MCP servers").with_aliases(vec!["list".to_owned()]),
                doc("rm", "<name>", "Remove an MCP server")
                    .with_aliases(vec!["remove".to_owned(), "delete".to_owned()]),
            ]),
        ];
        let mcp = explained(&docs, "mcp");
        assert!(
            mcp.contains("| `/mcp ls` | List configured MCP servers (alias: `/mcp list`) |"),
            "{mcp}"
        );
        assert!(
            mcp.contains(
                "| `/mcp rm <name>` | Remove an MCP server (alias: `/mcp remove`, `/mcp delete`) |"
            ),
            "{mcp}"
        );
        let list = explained(&docs, "mcp list");
        assert!(list.starts_with("**`/mcp ls`**"), "{list}");
        assert!(
            list.contains("Other spellings: `/mcp list`"),
            "the alias carries its parent: {list}"
        );
        assert_eq!(explained(&docs, "mcp ls"), list);
        assert_eq!(explained(&docs, "/mcp list"), list);
        let rm = explained(&docs, "mcp delete");
        assert!(rm.starts_with("**`/mcp rm <name>`**"), "{rm}");
        assert!(
            rm.contains("Other spellings: `/mcp remove`, `/mcp delete`"),
            "{rm}"
        );
        assert_eq!(
            explained(&docs, "mcp nope"),
            "There is no subcommand named `/mcp nope`; `/help /mcp` lists the ones it has"
        );
    }

    /// Every subcommand a built-in documents can be asked about, and `/help` says
    /// which nested commands it accepts.
    #[test]
    fn every_builtin_subcommand_can_be_asked_about() {
        let docs = crate::surface::listed(&builtins());
        let help = explained(&docs, "help");
        assert!(
            help.contains("`/help <command> <subcommand>`")
                && help.contains("`/help /<command> <subcommand>`"),
            "{help}"
        );
        for doc in &docs {
            for sub in &doc.subcommands {
                let path = format!("{} {}", doc.name, sub.name);
                let said = explained(&docs, &path);
                assert!(
                    !said.contains("There is no subcommand"),
                    "{path} is explained: {said}"
                );
                assert!(
                    said.starts_with(&format!("**`/{path}")),
                    "the heading names the full path: {said}"
                );
                for alias in &sub.aliases {
                    assert_eq!(
                        explained(&docs, &format!("{} {}", doc.name, alias)),
                        said,
                        "{alias} is another way to say {path}"
                    );
                }
            }
        }
        let plugin = explained(&docs, "plugin");
        assert!(plugin.contains("| `/plugin ls` | "), "{plugin}");
        assert!(plugin.contains("(alias: `/plugin list`)"), "{plugin}");
        let list = explained(&docs, "plugin list");
        assert!(list.starts_with("**`/plugin ls`**"), "{list}");
        assert!(list.contains("Other spellings: `/plugin list`"), "{list}");
        let set = explained(&docs, "config set");
        assert!(set.starts_with("**`/config set <key> <value>`**"), "{set}");
    }

    /// `/help <name>` is a question about one command, not a listing: the answer
    /// starts with the way that command is typed and does not repeat the table.
    #[tokio::test]
    async fn help_takes_a_command_name_and_answers_for_it() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "help").expect("`/help` is a command");
        command
            .run("resume", &surface, Fake::ready())
            .await
            .expect("asking about a command is not an error");

        let said = surface.said();
        assert_eq!(said.len(), 1, "one answer: {said:?}");
        assert!(
            said[0].starts_with("**`/resume [session-id]`**"),
            "{:?}",
            said[0]
        );
        assert!(
            !said[0].contains("| `"),
            "the answer is not the table: {:?}",
            said[0]
        );
    }

    /// The rows a reader's eye walks in the order a session is used: starting
    /// one, coming back to one, the model it asks, this list, and leaving. A
    /// command no built-in owns keeps its registered place after them.
    #[test]
    fn help_lists_the_commands_in_the_order_a_session_uses_them() {
        let commands = builtins();
        let said = listing(crate::surface::listed(&commands), None);
        let commands_part = said
            .split_once("\n**Shortcuts**\n\n")
            .expect("shortcuts follow the commands")
            .0;
        let named: Vec<&str> = commands_part
            .lines()
            .skip(4)
            .filter_map(|row| row.split('`').nth(1))
            .map(|spelled| spelled.split_whitespace().next().unwrap_or(spelled))
            .collect();
        assert_eq!(
            named,
            vec![
                "/new",
                "/resume",
                "/fork",
                "/rename",
                "/copy",
                "/model",
                "/effort",
                "/plugin",
                "/permissions",
                "/sandbox",
                "/system-prompt",
                "/inspect",
                "/theme",
                "/keybinds",
                "/config",
                "/changelog",
                "/reload",
                "/help",
                "/quit"
            ]
        );
    }

    /// The embedded notes are what a reader gets, under the version line the
    /// host reported, so a binary can say what changed without network access.
    #[tokio::test]
    async fn changelog_prints_the_embedded_notes_for_the_running_version() {
        let surface = Said::over(Arc::new(ConfigManager::new()));
        let info = BuildInfo::new()
            .with_version_line("0.9.0 (aarch64-apple-darwin)")
            .with_changelog("## [0.9.0] - 2026-12-20\n\n### Added\n\n- Something new\n");
        let commands = builtins_with(Some(info));
        let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

        changelog
            .run("", &surface, Fake::ready())
            .await
            .expect("the embedded changelog is shown");

        assert_eq!(surface.warned(), Vec::<String>::new());
        let said = surface.said();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].starts_with("# Changelog for Servo 0.9.0 (aarch64-apple-darwin)"),
            "{}",
            said[0]
        );
        assert!(said[0].contains("## [0.9.0] - 2026-12-20"), "{}", said[0]);
        assert!(said[0].contains("- Something new"), "{}", said[0]);
    }

    /// A build with no snapshot says it has none instead of printing an empty
    /// view, and names the running version so the gap is actionable.
    #[tokio::test]
    async fn changelog_without_an_embedded_snapshot_warns_explicitly() {
        let surface = Said::over(Arc::new(ConfigManager::new()));
        let info = BuildInfo::new().with_version_line("0.9.0 (aarch64-apple-darwin)");
        let commands = builtins_with(Some(info));
        let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

        changelog
            .run("", &surface, Fake::ready())
            .await
            .expect("a missing snapshot is reported, not an error");

        assert!(surface.said().is_empty(), "{:?}", surface.said());
        let warned = surface.warned();
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(
            warned[0].contains("No changelog is installed for Servo 0.9.0 (aarch64-apple-darwin)"),
            "{}",
            warned[0]
        );
    }

    /// A host that supplied no build facts is named as the reason, not guessed
    /// at from whatever version this crate happens to be compiled as.
    #[tokio::test]
    async fn changelog_without_build_information_warns_explicitly() {
        let surface = Said::over(Arc::new(ConfigManager::new()));
        let commands = builtins();
        let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

        changelog
            .run("", &surface, Fake::ready())
            .await
            .expect("missing build information is reported, not an error");

        assert!(surface.said().is_empty(), "{:?}", surface.said());
        let warned = surface.warned();
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(
            warned[0].contains("did not provide build information"),
            "{}",
            warned[0]
        );
    }

    /// `/changelog` reads the installed notes and takes nothing else.
    #[tokio::test]
    async fn changelog_refuses_arguments() {
        let surface = Said::over(Arc::new(ConfigManager::new()));
        let commands = builtins();
        let changelog = named(&commands, "changelog").expect("`/changelog` is a command");

        let error = changelog
            .run("extra", &surface, Fake::ready())
            .await
            .expect_err("arguments are refused");

        assert!(error.to_string().contains("takes no arguments"), "{error}");
        assert!(surface.said().is_empty(), "{:?}", surface.said());
        assert!(surface.warned().is_empty(), "{:?}", surface.warned());
    }

    /// `/sandbox` reports the posture the session was handed, including the
    /// network allowlist and paths, and never changes anything.
    #[tokio::test]
    async fn sandbox_reports_the_sessions_posture() {
        let policy = servo_agent_sdk::NetworkPolicy {
            mode: servo_agent_sdk::NetworkMode::Allowlist,
            allow: vec![
                servo_agent_sdk::HostPort::parse("example.com:443").expect("rule"),
                servo_agent_sdk::HostPort::parse("shadowed.test:443").expect("rule"),
            ],
            deny: vec![
                servo_agent_sdk::HostPort::parse("*.blocked.test").expect("rule"),
                servo_agent_sdk::HostPort::parse("shadowed.test").expect("rule"),
            ],
        };
        let posture = servo_agent_sdk::SandboxPosture {
            executor: "macos".to_owned(),
            available: true,
            sandboxed: true,
            summary: "macOS seatbelt: workspace, session, and temp writes only".to_owned(),
            workspace: Some(std::path::PathBuf::from("/work")),
            writable_paths: vec![std::path::PathBuf::from("/work")],
            protected_paths: vec![std::path::PathBuf::from("/home/me/.ssh")],
            network: policy,
            egress_broker: Some("127.0.0.1:4321".to_owned()),
            hosted_boundary_outside_containment: true,
            escalation_grants: 0,
        };
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "sandbox").expect("`/sandbox` is a command");
        command
            .run("", &surface, Fake::postured(posture))
            .await
            .expect("reporting posture is not an error");
        let said = surface.said();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("| Executor | `macos` |"), "{:?}", said[0]);
        assert!(said[0].contains("macOS seatbelt"), "{:?}", said[0]);
        assert!(said[0].contains("`allowlist`"), "{:?}", said[0]);
        assert!(said[0].contains("`example.com:443`"), "{:?}", said[0]);
        let allow_row = said[0]
            .lines()
            .find(|line| line.starts_with("| Allow |"))
            .expect("an allow row");
        assert!(!allow_row.contains("shadowed.test"), "{allow_row}");
        assert!(said[0].contains("`*.blocked.test`"), "{:?}", said[0]);
        assert!(said[0].contains("`/home/me/.ssh`"), "{:?}", said[0]);
        assert!(said[0].contains("127.0.0.1:4321"), "{:?}", said[0]);
        assert!(
            said[0].contains("Hosted commands") || said[0].contains("hosted"),
            "{:?}",
            said[0]
        );
    }

    fn record(
        decision: ApprovalDecision,
        by: ApprovalBy,
        grant: Option<Capabilities>,
    ) -> ApprovalRecord {
        ApprovalRecord {
            approval_id: "apr_1".into(),
            call_id: "call_1".into(),
            detail: Escalation {
                exit_code: Some(1),
                denials: Vec::new(),
                grant,
            },
            resolution: Some((decision, by)),
        }
    }

    #[test]
    fn permissions_lists_each_grant_with_its_extent_and_no_refusals() {
        let report = ApprovalReport {
            asks: true,
            headless: ApprovalPolicy::Never,
        };
        let grant = Some(Capabilities {
            write: vec!["/opt/out".to_owned()],
            network: Some(NetworkGrant::Open),
        });

        let said = permissions_markdown(
            report,
            &[
                record(ApprovalDecision::AllowOnce, ApprovalBy::User, grant.clone()),
                record(ApprovalDecision::AllowUnsandboxed, ApprovalBy::User, None),
                record(ApprovalDecision::Deny, ApprovalBy::Policy, grant),
            ],
        );

        assert!(said.contains("| A refused command asks | you |"), "{said}");
        assert!(said.contains("| Headless policy | `never` |"), "{said}");
        assert!(
            said.contains("| Granted by you, one run | write `/opt/out`, network access |"),
            "{said}"
        );
        assert!(
            said.contains("| Granted by you, one run | no sandbox |"),
            "{said}"
        );
        assert_eq!(said.matches("Granted by").count(), 2, "{said}");
    }

    #[test]
    fn permissions_name_a_hook_as_the_granter() {
        let report = ApprovalReport {
            asks: true,
            headless: ApprovalPolicy::Never,
        };

        let said = permissions_markdown(
            report,
            &[record(
                ApprovalDecision::AllowOnce,
                ApprovalBy::Hook,
                Some(Capabilities {
                    write: vec!["/opt/out".to_owned()],
                    network: None,
                }),
            )],
        );

        assert!(
            said.contains("| Granted by hook, one run | write `/opt/out` |"),
            "{said}"
        );
    }

    #[test]
    fn permissions_with_nothing_granted_says_so() {
        let report = ApprovalReport {
            asks: false,
            headless: ApprovalPolicy::Always,
        };

        let said = permissions_markdown(report, &[]);

        assert!(said.contains("the headless policy"), "{said}");
        assert!(
            said.contains("| Granted this session | nothing |"),
            "{said}"
        );
    }

    #[tokio::test]
    async fn permissions_takes_only_ls_or_list_and_says_when_there_is_no_policy() {
        let commands = builtins();
        let command = named(&commands, "permissions").expect("`/permissions` is a command");
        for (args, expected) in [
            ("grant", "takes nothing, `ls`, or `list`"),
            ("ls", "no approval policy"),
            ("list", "no approval policy"),
        ] {
            let surface = Said::new();
            command
                .run(args, &surface, Fake::ready())
                .await
                .expect("not an error");
            assert!(surface.said()[0].contains(expected), "{args}");
        }
    }

    #[test]
    fn the_posture_names_how_many_escalations_were_granted() {
        let posture = servo_agent_sdk::SandboxPosture {
            executor: "macos".to_owned(),
            available: true,
            sandboxed: true,
            summary: String::new(),
            workspace: None,
            writable_paths: Vec::new(),
            protected_paths: Vec::new(),
            network: servo_agent_sdk::NetworkPolicy::default(),
            egress_broker: None,
            hosted_boundary_outside_containment: true,
            escalation_grants: 0,
        };

        assert!(
            posture_markdown(&posture, 2)
                .contains("| Escalations granted | 2 (see `/permissions`) |")
        );
        assert!(!posture_markdown(&posture, 0).contains("Escalations"));
    }

    /// A session that was never handed a posture says so rather than inventing one.
    #[tokio::test]
    async fn sandbox_without_a_posture_says_so() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "sandbox").expect("`/sandbox` is a command");
        command
            .run("", &surface, Fake::ready())
            .await
            .expect("a missing posture is not an error");
        let said = surface.said();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("no sandbox posture"), "{:?}", said[0]);
    }

    /// An alias is a second way to reach the same command, not a second command:
    /// `/quit` leaves from either name.
    #[test]
    fn an_alias_reaches_the_command_it_aliases() {
        let commands = builtins();
        let quit = named(&commands, "quit").expect("the surface can be left");
        let exit = named(&commands, "exit").expect("`/exit` is the same command");
        let q = named(&commands, "q").expect("`/q` is the same command");
        assert_eq!(quit.name(), exit.name());
        assert_eq!(quit.name(), q.name());
        assert!(named(&commands, "nothing").is_none());
    }

    /// A session's last change reads as a time on the day it happened, a day within
    /// the year, and a dated day once the year is the thing that tells it apart.
    #[test]
    fn a_session_is_dated_by_how_long_ago_it_moved() {
        let today = days(2026, 3, 4);
        assert_eq!(days(1970, 1, 1), 0, "the day count is from the epoch");
        assert_eq!(when_at("2026-03-04T14:02:33.123Z", today), "14:02");
        assert_eq!(when_at("2026-02-26T09:00:00.000Z", today), "Feb 26");
        assert_eq!(when_at("2024-02-26T09:00:00.000Z", today), "Feb 26 2024");
        assert_eq!(when_at("not a stamp", today), "not a stamp");
        // Last year is last year however few days ago it was, and the same month a
        // year ago is still this year's day.
        assert_eq!(when_at("2025-12-31T23:00:00.000Z", today), "Dec 31 2025");
        let later = days(2026, 1, 2);
        assert_eq!(when_at("2025-12-31T23:00:00.000Z", later), "Dec 31 2025");
        assert_eq!(when_at("2026-01-01T08:00:00.000Z", later), "Jan 1");
    }

    /// Switching the model is asked of the session, and asked of it only when it
    /// has nothing in flight: `set_model` between turns is the one that does not
    /// wait for the turn, so a command running mid-turn says why instead of
    /// freezing the screen until the reply is done.
    #[tokio::test]
    async fn asking_for_a_model_waits_for_the_turn_to_end() {
        let busy = Fake::mid_turn();
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("gpt-5", &surface, busy.clone())
            .await
            .expect("a busy session is not an error");

        assert!(
            busy.switches().is_empty(),
            "the session was asked mid-turn: {:?}",
            busy.switches()
        );
        assert!(
            surface
                .said()
                .iter()
                .any(|said| said.contains("running a turn")),
            "the surface did not say why: {:?}",
            surface.said()
        );
    }

    /// Asked for nothing, `/model` answers instead of prompting: which model a
    /// session runs is a fact about it, and the place to read that fact is not a
    /// menu that changes it. It is the session's fact and not the log's, so a
    /// session that has sent no turn yet still names the model it would ask.
    #[tokio::test]
    async fn a_bare_model_command_says_which_model_is_set() {
        let idle = Fake::showing("anthropic", "claude-sonnet-5");
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("", &surface, idle.clone())
            .await
            .expect("reading the model is not an error");

        assert_eq!(
            idle.switches(),
            Vec::<String>::new(),
            "reading does not switch"
        );
        assert_eq!(
            surface.said(),
            vec!["Model is currently set to `anthropic/claude-sonnet-5`".to_owned()]
        );
    }

    /// A session that cannot say which model it would ask says that, rather than
    /// naming an empty one.
    #[tokio::test]
    async fn a_bare_model_command_with_nothing_to_name_says_so() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("", &surface, Fake::ready())
            .await
            .expect("a fresh session is not an error");

        assert_eq!(
            surface.said(),
            vec!["No model is known for this session".to_owned()]
        );
    }

    /// An idle session is asked for the model the command was given, and the
    /// surface says which one it ended up on.
    #[tokio::test]
    async fn an_idle_session_is_switched_to_the_model_it_was_told() {
        let idle = Fake::ready();
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("gpt-5", &surface, idle.clone())
            .await
            .expect("switching an idle session is not an error");

        assert_eq!(idle.switches(), vec!["gpt-5".to_owned()]);
        assert!(
            surface.said().iter().any(|said| said.contains("`gpt-5`")),
            "the surface did not say what it switched to: {:?}",
            surface.said()
        );
    }

    /// A stamp the store did not write in the one form it writes is shown as it
    /// was written rather than guessed at, so a row never says a date it made up.
    #[test]
    fn a_stamp_that_is_not_a_date_is_shown_as_it_was_written() {
        let today = days(2026, 3, 4);
        assert_eq!(
            when_at("2026-03T14:02:00.000Z", today),
            "2026-03T14:02:00.000Z",
            "a day with no date in it"
        );
        assert_eq!(
            when_at("abcd-03-04T14:02:00.000Z", today),
            "abcd-03-04T14:02:00.000Z",
            "a year that is not a number"
        );
        assert_eq!(
            when_at("2026-13-04T14:02:00.000Z", today),
            "2026-13-04T14:02:00.000Z",
            "a month that is not a month"
        );
        assert_eq!(
            when_at("2026-00-04T14:02:00.000Z", today),
            "2026-00-04T14:02:00.000Z",
            "a month before the first one"
        );
    }

    /// A row is read against this machine's clock, which is the only clock the
    /// surface has: a session from before it is older than the year it is shown
    /// in, and the id beside it is the one `--resume` takes.
    #[test]
    fn a_row_is_read_against_this_machines_clock() {
        assert_eq!(when("1970-01-01T00:00:00.000Z"), "Jan 1 1970");
        assert_eq!(when("not a stamp"), "not a stamp");
        assert!(today() > 0, "the clock was not read");
    }

    /// `/new` starts a session in the directory the surface is in, says what went
    /// wrong starting it, and shows it in place of the one on screen.
    #[tokio::test]
    async fn a_new_session_starts_here_and_is_shown() {
        let manager = Arc::new(Manager::opening(&["no startup hook was run"]));
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "new").expect("`/new` is a command");

        command
            .run("", &surface, Fake::ready())
            .await
            .expect("a new session is not an error");

        let created = manager.created();
        assert_eq!(created.len(), 1, "one session was asked for");
        assert_eq!(
            created[0].cwd.as_deref(),
            Some(here().expect("a working directory").as_path()),
            "the session works where the surface was started"
        );
        assert_eq!(created[0].model, None, "it starts on the usual model");
        assert_eq!(
            surface.switched(),
            vec!["fake".to_owned()],
            "the surface shows the session it started"
        );
        assert_eq!(
            surface.warned(),
            vec!["no startup hook was run".to_owned()],
            "what went wrong starting it is warned of before it is shown"
        );
        assert!(
            surface.said().is_empty(),
            "a warning is not printed as the Markdown of a command's output: {:?}",
            surface.said()
        );
    }

    /// `/clear` is `/new` under the name a person reaches for to start over: the
    /// session that held the conversation is kept and named, so clearing the screen
    /// never costs one. A session that never ran a turn has nothing to come back to.
    #[tokio::test]
    async fn clearing_starts_a_new_session_and_names_the_one_it_leaves() {
        let commands = builtins();
        let clear = named(&commands, "clear").expect("`/clear` is a command");
        assert_eq!(clear.name(), "new", "the same command under another name");

        let manager = Arc::new(Manager::opening(&[]));
        let surface = Said::over(manager.clone());
        clear
            .run("", &surface, Fake::worked())
            .await
            .expect("a clear is not an error");
        assert_eq!(surface.switched(), vec!["fake".to_owned()]);
        assert_eq!(
            surface.said(),
            vec!["The previous session is `fake`; `/resume fake` opens it again.".to_owned()]
        );

        let manager = Arc::new(Manager::opening(&[]));
        let surface = Said::over(manager.clone());
        clear
            .run("", &surface, Fake::ready())
            .await
            .expect("a clear is not an error");
        assert_eq!(surface.switched(), vec!["fake".to_owned()]);
        assert!(
            surface.said().is_empty(),
            "a session that ran nothing is not worth naming: {:?}",
            surface.said()
        );
    }

    /// `/copy` takes the number of a reply and nothing else, and says what is wrong
    /// with anything it will not copy rather than copying nothing.
    #[tokio::test]
    async fn copying_with_nothing_to_copy_or_a_bad_number_says_so() {
        let commands = builtins();
        let copy = named(&commands, "copy").expect("`/copy` is a command");
        let surface = Said::new();
        for bad in ["0", "-1", "two", "1 2", "1.5"] {
            let error = copy
                .run(bad, &surface, Fake::ready())
                .await
                .expect_err("a number that names no reply");
            assert!(
                format!("{error}").contains("counting back from the newest"),
                "`{bad}`: {error}"
            );
        }
        let error = copy
            .run("", &surface, Fake::ready())
            .await
            .expect_err("a session with nothing said");
        assert!(
            format!("{error}").contains("there is no reply to copy yet"),
            "{error}"
        );
        assert!(surface.said().is_empty(), "{:?}", surface.said());
    }

    /// `/fork` copies this session at its latest finished turn, opens the copy,
    /// and shows it, saying how to come back to the source.
    #[tokio::test]
    async fn a_fork_is_made_opened_and_shown() {
        let manager = Arc::new(Manager::opening(&["a plugin had something to say"]));
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "fork").expect("`/fork` is a command");

        command
            .run("", &surface, Fake::worked())
            .await
            .expect("a fork is not an error");

        assert_eq!(manager.forked(), vec![ForkOpts::new("fake")]);
        assert_eq!(
            manager.resumed(),
            vec![ResumeTarget::Id("forked".to_owned())],
            "the fork is what is opened"
        );
        assert_eq!(surface.switched(), vec!["fake".to_owned()]);
        assert_eq!(
            surface.warned(),
            vec!["a plugin had something to say".to_owned()],
            "what the fork's session warned of is a warning"
        );
        assert_eq!(
            surface.said(),
            vec![
                "Forked `fake` at turn 2 into `forked`; `/resume fake` goes back to the source"
                    .to_owned(),
            ]
        );
    }

    /// `/rename` names the session with what follows it, trimmed, and says so.
    #[tokio::test]
    async fn a_session_is_renamed_with_the_words_after_the_command() {
        let surface = Said::over(Arc::new(Manager::opening(&[])));
        let commands = builtins();
        let command = named(&commands, "rename").expect("`/rename` is a command");
        let session = Fake::ready();

        command
            .run("  parser rewrite ", &surface, session.clone())
            .await
            .expect("a rename is not an error");

        assert_eq!(session.renames(), vec!["parser rewrite".to_owned()]);
        assert_eq!(
            surface.said(),
            vec!["The session is now named `parser rewrite`".to_owned()]
        );
        assert!(surface.switched().is_empty(), "a rename keeps the session");
    }

    /// A name is a record, not a turn: it does not wait for the one that runs.
    #[tokio::test]
    async fn a_session_is_renamed_while_a_turn_is_running() {
        let surface = Said::over(Arc::new(Manager::opening(&[])));
        let commands = builtins();
        let command = named(&commands, "rename").expect("`/rename` is a command");
        let session = Fake::mid_turn();

        command
            .run("mid turn", &surface, session.clone())
            .await
            .expect("a rename is not an error");

        assert_eq!(session.renames(), vec!["mid turn".to_owned()]);
    }

    /// Nothing after the command is a usage line, and nothing is renamed.
    #[tokio::test]
    async fn rename_with_no_name_says_how_it_is_used() {
        let surface = Said::over(Arc::new(Manager::opening(&[])));
        let commands = builtins();
        let command = named(&commands, "rename").expect("`/rename` is a command");
        let session = Fake::ready();

        for args in ["", "   "] {
            command
                .run(args, &surface, session.clone())
                .await
                .expect("a missing name is not an error");
        }

        assert!(session.renames().is_empty());
        assert_eq!(
            surface.said(),
            vec!["`/rename` takes the name to give this session: `/rename <name>`".to_owned(); 2]
        );
    }

    /// A refusal is the person's to hear, with the reason the session gave.
    #[tokio::test]
    async fn a_name_the_session_refuses_is_reported_with_its_reason() {
        let surface = Said::over(Arc::new(Manager::opening(&[])));
        let commands = builtins();
        let command = named(&commands, "rename").expect("`/rename` is a command");

        command
            .run("a name", &surface, Fake::refusing())
            .await
            .expect("a refusal is not an error");

        assert_eq!(
            surface.said(),
            vec![
                "The session could not be renamed: the session log could not be written".to_owned()
            ]
        );
    }

    /// A turn named on the line is the turn the fork ends on, and a turn that
    /// did not simply complete is said to have ended the way it did.
    #[tokio::test]
    async fn a_fork_at_a_named_turn_says_how_that_turn_ended() {
        let manager = Arc::new(Manager::opening(&[]));
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "fork").expect("`/fork` is a command");

        command
            .run(" 1 ", &surface, Fake::worked())
            .await
            .expect("a fork is not an error");

        assert_eq!(manager.forked(), vec![ForkOpts::new("fake").at(1)]);
        assert_eq!(
            surface.said(),
            vec![
                "Forked `fake` at turn 1 (interrupted) into `forked`; `/resume fake` goes back to the source"
                    .to_owned()
            ]
        );
    }

    /// What `/fork` cannot do is said in the transcript, and nothing is forked or
    /// switched to: a line that is not a turn, a session in the middle of one, and
    /// a session with no finished turn.
    #[tokio::test]
    async fn a_fork_that_cannot_be_made_here_says_why() {
        let commands = builtins();
        let command = named(&commands, "fork").expect("`/fork` is a command");
        let usage = "`/fork` takes a turn counted from 1, or nothing for the latest finished turn";
        let cases: [(&str, Arc<Fake>, &str); 4] = [
            ("two", Fake::worked(), usage),
            ("0", Fake::worked(), usage),
            (
                "",
                Fake::mid_turn(),
                "This session is running a turn; interrupt it with Esc, then fork",
            ),
            (
                "",
                Fake::ready(),
                "This session has no finished turn to fork",
            ),
        ];
        for (args, session, said) in cases {
            let manager = Arc::new(Manager::opening(&[]));
            let surface = Said::over(manager.clone());
            command
                .run(args, &surface, session)
                .await
                .expect("a refusal is not an error");
            assert_eq!(surface.said(), vec![said.to_owned()], "{args:?}");
            assert!(manager.forked().is_empty(), "{args:?}");
            assert!(surface.switched().is_empty(), "{args:?}");
        }
    }

    /// A refused fork is the command's error, and a fork the manager made but
    /// could not open is still named, so it is not lost behind the failure.
    #[tokio::test]
    async fn a_fork_the_store_refuses_or_cannot_open_is_reported() {
        let commands = builtins();
        let command = named(&commands, "fork").expect("`/fork` is a command");

        let refusing = Arc::new(Manager {
            fork_fails: Some("cannot fork fake: turn 3 has not finished".to_owned()),
            ..Manager::empty()
        });
        let surface = Said::over(refusing.clone());
        let error = command
            .run("3", &surface, Fake::worked())
            .await
            .expect_err("a refused fork is an error");
        assert!(
            format!("{error}").contains("turn 3 has not finished"),
            "{error}"
        );
        assert!(refusing.resumed().is_empty());
        assert!(surface.switched().is_empty());

        let unopened = Arc::new(Manager::failing(Error::Other("the disk is full".into())));
        let surface = Said::over(unopened.clone());
        command
            .run("", &surface, Fake::worked())
            .await
            .expect("the fork was made");
        assert_eq!(
            surface.said(),
            vec![
                "Forked `fake` at turn 2 into `forked`, but it could not be opened: the disk is full"
                    .to_owned()
            ]
        );
        assert!(surface.switched().is_empty());
    }

    /// A working directory that is gone fails the resume that follows the fork, and
    /// by then the fork is stored with nothing said about it: it is read first, so
    /// nothing is made. The test changes the process's directory, which is only its
    /// own because the suite runs each test in a process of its own.
    #[tokio::test]
    async fn a_working_directory_that_is_gone_makes_no_fork() {
        let gone = std::env::temp_dir().join(format!("servo-fork-cwd-{}", std::process::id()));
        std::fs::create_dir_all(&gone).expect("a directory");
        std::env::set_current_dir(&gone).expect("move into it");
        std::fs::remove_dir(&gone).expect("remove it");
        let manager = Arc::new(Manager::opening(&[]));
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "fork").expect("`/fork` is a command");

        let result = command.run("", &surface, Fake::worked()).await;

        assert!(result.is_err(), "the command reports it cannot start");
        assert!(manager.forked().is_empty(), "no fork was made");
        assert!(manager.resumed().is_empty());
    }

    /// A long title is cut apart from the mark, so a fork of a session with a long
    /// title still says it is one in the room an 80-column picker gives a label.
    #[test]
    fn a_long_title_is_cut_before_the_fork_mark_and_not_through_it() {
        let long = "write the whole parser again from the grammar up, lazily, in one pass";
        let mut fork = meta("01ARZ3NDEKTSV4RRFFQ69G5FAW", Some(long));
        fork.forked_from = Some(servo_agent_sdk::ForkedFrom {
            session_id: SessionId::new("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
            turn: 1,
            seq: 10,
        });

        let label = pick_label(&fork);

        assert!(label.ends_with(" (forked)"), "{label}");
        assert!(
            label.contains('…'),
            "the title gave up its own end: {label}"
        );
        assert!(crate::list::cells(&label) <= 48, "{label}");

        let source = pick_label(&meta("01ARZ3NDEKTSV4RRFFQ69G5FAV", Some(long)));
        assert_eq!(
            source, long,
            "a session that is not a fork keeps its whole title"
        );
        assert_eq!(
            pick_label(&meta("a", None)),
            "Untitled session",
            "and one with no title is still named"
        );
    }

    /// A short title is not cut, and the mark follows it.
    #[test]
    fn a_short_title_keeps_all_of_itself_before_the_fork_mark() {
        let mut fork = meta("a", Some("a title"));
        fork.forked_from = Some(servo_agent_sdk::ForkedFrom {
            session_id: SessionId::new("b"),
            turn: 1,
            seq: 1,
        });
        assert_eq!(pick_label(&fork), "a title (forked)");
    }

    #[test]
    fn a_fork_is_listed_as_forked() {
        let mut fork = meta("01ARZ3NDEKTSV4RRFFQ69G5FAW", Some("a title"));
        fork.forked_from = Some(servo_agent_sdk::ForkedFrom {
            session_id: SessionId::new("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
            turn: 4,
            seq: 30,
        });
        assert_eq!(lineage(&fork).as_deref(), Some("(forked)"));
        assert_eq!(lineage(&meta("a", None)), None);
        assert_eq!(ended(TurnReason::Error), " (ended in an error)");
        assert_eq!(ended(TurnReason::Stopped), " (stopped by a plugin)");
    }

    /// A session that could not be started is the person's to hear: nothing is
    /// switched to, and the failure is the command's.
    #[tokio::test]
    async fn a_new_session_that_could_not_start_says_so() {
        let manager = Arc::new(Manager::failing(Error::Other("the disk is full".into())));
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "new").expect("`/new` is a command");

        let error = command
            .run("", &surface, Fake::ready())
            .await
            .expect_err("a session that did not start is an error");
        assert!(format!("{error}").contains("the disk is full"), "{error}");
        assert!(
            surface.switched().is_empty(),
            "the surface stayed on the session it had: {:?}",
            surface.switched()
        );
    }

    /// Resuming in a directory that never ran a session says there is nothing to
    /// resume rather than opening an empty list.
    #[tokio::test]
    async fn resuming_a_directory_with_no_session_says_so() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "resume").expect("`/resume` is a command");

        command
            .run("", &surface, Fake::ready())
            .await
            .expect("nothing to resume is not an error");

        assert_eq!(
            surface.said(),
            vec!["There is no session in this directory to resume".to_owned()]
        );
        assert!(
            surface.asked().is_empty(),
            "nobody was asked to choose between nothing: {:?}",
            surface.asked()
        );
    }

    /// The list is what the person chooses between: every session in this
    /// directory, named by its title or by what it is, with the time it last moved
    /// and the id the row stands for beside it.
    #[tokio::test]
    async fn a_resumed_session_is_the_row_that_was_picked() {
        let manager = Arc::new(Manager::listing(
            vec![
                meta("a1b2c3d4", Some("a session with a title")),
                meta("e5f6a7b8", None),
            ],
            &["one session could not be read"],
        ));
        let surface = Said::over(manager.clone()).picking(1);
        let commands = builtins();
        let command = named(&commands, "resume").expect("`/resume` is a command");

        command
            .run("", &surface, Fake::ready())
            .await
            .expect("a session this directory ran");

        assert_eq!(
            surface.warned(),
            vec!["one session could not be read".to_owned()],
            "a session the walk had to leave out is named before the list"
        );
        let asked = surface.asked();
        assert_eq!(asked.len(), 1, "one list was shown");
        assert_eq!(
            asked[0]
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            ["a session with a title", "Untitled session",],
            "a session that was never titled is named by what it is"
        );
        assert_eq!(
            asked[0][0].trailing.as_deref(),
            Some("a1b2c3d4"),
            "the id the row stands for is on it"
        );
        let detail = asked[0][0].detail.clone().expect("a second line");
        assert!(
            detail.ends_with(" · a/model"),
            "the time it last moved and its model: {detail}"
        );
        assert_eq!(
            manager.resumed(),
            vec![ResumeTarget::Id("e5f6a7b8".to_owned())],
            "the row that was picked is the one that comes back"
        );
        assert_eq!(surface.switched(), vec!["fake".to_owned()]);
    }

    /// Backing out of the list resumes nothing, and a pick that is no longer a row
    /// is the same nothing rather than an error.
    #[tokio::test]
    async fn a_list_that_was_backed_out_of_resumes_nothing() {
        let manager = Arc::new(Manager::listing(
            vec![meta("a1b2c3d4", Some("a session"))],
            &[],
        ));
        let backed_out = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "resume").expect("`/resume` is a command");
        command
            .run("", &backed_out, Fake::ready())
            .await
            .expect("backing out is not an error");
        assert!(manager.resumed().is_empty(), "no session came back");
        assert!(backed_out.switched().is_empty());

        let stale = Said::over(manager.clone()).picking(9);
        command
            .run("", &stale, Fake::ready())
            .await
            .expect("a row that is gone is not an error");
        assert!(manager.resumed().is_empty(), "the pick named no session");
        assert!(stale.switched().is_empty());
    }

    /// A session another process is writing is not opened, and the person is told
    /// which process to go back to instead of the surface leaving over it.
    #[tokio::test]
    async fn a_session_another_process_holds_is_said_rather_than_left_over() {
        let manager = Arc::new(Manager::failing(Error::Locked(
            "held by servo (4242) in another terminal".into(),
        )));
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "resume").expect("`/resume` is a command");

        command
            .run("a1b2c3d4", &surface, Fake::ready())
            .await
            .expect("a locked session is said, not raised");

        assert_eq!(
            manager.resumed(),
            vec![ResumeTarget::Id("a1b2c3d4".to_owned())],
            "the id on the line is the one asked for"
        );
        let said = surface.said();
        assert_eq!(said.len(), 1, "one line was said: {said:?}");
        assert!(said[0].contains("4242"), "it names the process: {said:?}");
        assert!(surface.switched().is_empty());
    }

    /// Any other reason a session cannot be opened is the command's failure, which
    /// is what the loop turns into a failure row.
    #[tokio::test]
    async fn a_session_that_could_not_be_opened_is_an_error() {
        let manager = Arc::new(Manager::failing(Error::Other("the log is corrupt".into())));
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let command = named(&commands, "resume").expect("`/resume` is a command");

        let error = command
            .run("a1b2c3d4", &surface, Fake::ready())
            .await
            .expect_err("a session that did not open is an error");
        assert!(format!("{error}").contains("the log is corrupt"), "{error}");
        assert!(surface.switched().is_empty());
    }

    /// A bare `/model` answers rather than offering a menu: the model in use is a
    /// fact about the session, and the command that changes it is the one given a
    /// name. A session that will not take a model says why instead of the surface
    /// claiming it did.
    #[tokio::test]
    async fn a_model_that_was_not_taken_is_said_rather_than_claimed() {
        let refusing = Fake::refusing();
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "model").expect("`/model` is a command");
        command
            .run("a/one", &surface, refusing.clone())
            .await
            .expect("a session that will not switch is not an error");
        assert_eq!(refusing.switches(), vec!["a/one".to_owned()]);
        let said = surface.said();
        assert_eq!(said.len(), 1, "one line was said: {said:?}");
        assert!(
            said[0].contains("could not be switched to `a/one`"),
            "it names what was asked for: {said:?}"
        );
        assert!(
            said[0].contains("model.changed"),
            "it quotes the reason the session gave: {said:?}"
        );
    }

    /// A bare `/effort` reports the level the next turn asks for and the levels
    /// the model offers, so the person can choose without guessing.
    #[tokio::test]
    async fn a_bare_effort_command_says_the_level_and_the_levels() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "effort").expect("`/effort` is a command");
        command
            .run("", &surface, Fake::effort(Some("high"), &["low", "high"]))
            .await
            .expect("reporting effort is not an error");
        let said = surface.said();
        assert_eq!(said.len(), 1, "one line was said: {said:?}");
        assert!(
            said[0].contains("currently set to `high`"),
            "it names the level in effect: {said:?}"
        );
        assert!(
            said[0].contains("`low`, `high`"),
            "it names every level the model supports: {said:?}"
        );
    }

    /// A model with no levels and no level in force says so plainly instead of
    /// printing an empty list.
    #[tokio::test]
    async fn a_bare_effort_command_with_no_levels_says_so() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "effort").expect("`/effort` is a command");
        command
            .run("", &surface, Fake::effort(None, &[]))
            .await
            .expect("reporting effort is not an error");
        assert_eq!(
            surface.said(),
            vec!["No reasoning effort is set. This model declares no reasoning levels".to_owned()]
        );
    }

    /// Naming a supported level changes what the session asks for, and the
    /// confirmation is the level in effect rather than a claim of the request.
    #[tokio::test]
    async fn a_supported_effort_is_set_and_reported() {
        let session = Fake::effort(None, &["low", "medium", "high"]);
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "effort").expect("`/effort` is a command");
        command
            .run("medium", &surface, session.clone())
            .await
            .expect("a supported level is not an error");
        assert_eq!(session.efforts(), vec![Some("medium".to_owned())]);
        assert_eq!(session.reasoning().effort.as_deref(), Some("medium"));
        assert_eq!(
            surface.said(),
            vec!["The reasoning effort is now `medium`".to_owned()]
        );
    }

    /// A level the model does not offer is refused, says why, and leaves the
    /// session's effort alone; the alias is the same command.
    #[tokio::test]
    async fn an_unsupported_effort_is_refused_and_leaves_the_session() {
        let session = Fake::effort(Some("low"), &["low", "high"]);
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "thinking").expect("`/thinking` is an alias");
        command
            .run("max", &surface, session.clone())
            .await
            .expect("a refusal is said, not raised");
        assert_eq!(session.efforts(), vec![Some("max".to_owned())]);
        assert_eq!(
            session.reasoning().effort.as_deref(),
            Some("low"),
            "the session stayed on the level it had"
        );
        let said = surface.said();
        assert_eq!(said.len(), 1, "one line was said: {said:?}");
        assert!(
            said[0].contains("could not be set to `max`"),
            "it names what was asked for: {said:?}"
        );
        assert!(
            said[0].contains("not a reasoning effort this model supports"),
            "it quotes the reason the session gave: {said:?}"
        );
    }

    /// A turn in flight refuses `/effort` before asking the session, telling the
    /// person to interrupt first instead of changing the level under the turn.
    #[tokio::test]
    async fn changing_effort_waits_for_the_turn_to_end() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "effort").expect("`/effort` is a command");
        let busy = Fake::mid_turn();
        command
            .run("high", &surface, busy.clone())
            .await
            .expect("a running turn is said, not raised");
        assert_eq!(
            surface.said(),
            vec![
                "This session is running a turn; interrupt it with Esc, then change the reasoning effort"
                    .to_owned()
            ]
        );
        assert!(
            busy.efforts().is_empty(),
            "the running session was not asked"
        );
    }

    /// A bare `/effort` only reads state, so a turn in flight can still be
    /// answered without waiting for it to end.
    #[tokio::test]
    async fn a_bare_effort_command_answers_while_a_turn_is_running() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "effort").expect("`/effort` is a command");
        command
            .run("", &surface, Fake::mid_turn())
            .await
            .expect("reading effort is not an error");
        assert_eq!(
            surface.said(),
            vec!["No reasoning effort is set. This model declares no reasoning levels".to_owned()]
        );
    }

    /// A session whose log will not take the change says why instead of the
    /// surface claiming the level moved.
    #[tokio::test]
    async fn an_effort_the_session_will_not_take_is_said_rather_than_claimed() {
        let session = Fake::refusing_effort(&["low", "high"]);
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "effort").expect("`/effort` is a command");
        command
            .run("high", &surface, session.clone())
            .await
            .expect("a session that will not change is not an error");
        assert_eq!(session.efforts(), vec![Some("high".to_owned())]);
        let said = surface.said();
        assert_eq!(said.len(), 1, "one line was said: {said:?}");
        assert!(
            said[0].contains("could not be set to `high`"),
            "it names what was asked for: {said:?}"
        );
        assert!(
            said[0].contains("reasoning.changed"),
            "it quotes the reason the session gave: {said:?}"
        );
    }

    /// Leaving is the surface's own command: the session is closed by the loop, so
    /// all `/quit` does is ask the surface to go.
    #[tokio::test]
    async fn quitting_leaves_the_surface() {
        let surface = Said::new();
        let commands = builtins();
        let command = named(&commands, "quit").expect("`/quit` is a command");
        command
            .run("", &surface, Fake::ready())
            .await
            .expect("leaving is not an error");
        assert!(surface.quit(), "the surface was not asked to leave");
    }

    /// A probe of no duration is how a command tells a running turn from an idle
    /// session without waiting for either.
    #[tokio::test]
    async fn a_running_turn_is_told_apart_from_an_idle_session() {
        assert!(running(&*Fake::mid_turn()).await, "a turn is in flight");
        assert!(!running(&*Fake::ready()).await, "nothing is in flight");
    }

    struct PluginManager {
        rows: Vec<PluginListing>,
    }

    #[async_trait]
    impl SessionManager for PluginManager {
        async fn create(&self, _: CreateOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn resume(&self, _: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager resumes nothing".into()))
        }

        async fn list(&self, _: ListFilter) -> Result<servo_agent_sdk::Listing> {
            Ok(servo_agent_sdk::Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
            Ok(())
        }

        fn plugins(&self) -> Result<Vec<PluginListing>> {
            Ok(self.rows.clone())
        }

        fn set_plugin_enabled(&self, name: &str, enabled: bool) -> Result<PluginToggle> {
            let mut row = self
                .rows
                .iter()
                .find(|row| row.id == name)
                .cloned()
                .ok_or_else(|| Error::Invalid(format!("no plugin named `{name}`")))?;
            row.enabled = enabled;
            Ok(PluginToggle {
                apply: row.apply(),
                plugin: row,
                config_path: Some("/home/me/.servo/config.json".into()),
                changed: true,
            })
        }
    }

    fn plugin_row(
        id: &str,
        enabled: bool,
        contributions: PluginContributionsListing,
    ) -> PluginListing {
        PluginListing {
            id: id.to_owned(),
            version: "1.2.3".to_owned(),
            description: "a test plugin".to_owned(),
            enabled,
            required: false,
            owns_frontend: false,
            contributions,
        }
    }

    struct LiveStatus;

    impl StatusContribution for LiveStatus {
        fn id(&self) -> &'static str {
            "waiting"
        }

        fn status(&self) -> Option<String> {
            Some("Testing...".to_owned())
        }
    }

    #[tokio::test]
    async fn reload_reports_what_it_refreshed_and_replaces_the_slash_commands() {
        let surface = Said::new();
        let commands = builtins();
        let reload = named(&commands, "reload").expect("`/reload` is a command");
        reload
            .run("", &surface, Fake::ready())
            .await
            .expect("the reload succeeds");
        let said = surface.said();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("**Reloaded**"), "{}", said[0]);
        assert!(said[0].contains("sha256:aaaaaaaaaaaa"), "{}", said[0]);
        assert!(said[0].contains("`core` 1.0.0"), "{}", said[0]);
        assert!(said[0].contains("`/reload`"), "{}", said[0]);
        assert!(
            said[0]
                .ends_with("**Warnings**\n\n- the sandbox executor changed from `macos` to `none`"),
            "{}",
            said[0]
        );
        assert!(
            surface
                .replaced()
                .is_some_and(|commands| commands.iter().any(|command| command.name() == "reload")),
            "the refreshed command list is installed"
        );
        assert!(
            surface
                .replaced_statuses()
                .is_some_and(|statuses| statuses.len() == 1 && statuses[0].id() == "waiting"),
            "the refreshed status list is installed"
        );
    }

    #[tokio::test]
    async fn reload_reports_a_failure_and_keeps_the_session_and_rejects_arguments() {
        let surface = Said::new();
        let commands = builtins();
        let reload = named(&commands, "reload").expect("`/reload` is a command");
        let error = reload
            .run("", &surface, Fake::reload_failing())
            .await
            .expect_err("the refresh failed");
        assert!(error.to_string().contains("reload failed"), "{error}");
        assert!(
            error.to_string().contains("kept its previous prompt"),
            "{error}"
        );
        assert!(surface.said().is_empty());
        assert!(surface.replaced().is_none());
        let error = reload
            .run("everything", &surface, Fake::ready())
            .await
            .expect_err("arguments are refused");
        assert!(error.to_string().contains("takes no arguments"), "{error}");
    }

    #[tokio::test]
    async fn plugin_lists_contributions_and_toggles_through_the_manager() {
        let contributions = PluginContributionsListing {
            commands: vec!["run".into()],
            hooks: vec![servo_agent_sdk::HookListing {
                point: "session.start".into(),
                priority: 0,
            }],
            prompts: vec![servo_agent_sdk::PluginPromptListing {
                id: "base".into(),
                order: 0,
            }],
            slash_commands: vec!["slash".into()],
            prompt_adornments: vec![servo_agent_sdk::PluginAdornmentListing {
                id: "banner".into(),
                slot: servo_agent_sdk::PromptAdornmentSlot::AboveLeft,
                order: 0,
            }],
            statuses: vec![servo_agent_sdk::PluginStatusListing {
                id: "waiting".into(),
                priority: 3,
            }],
            frontends: vec!["tui".into()],
            secret_stores: vec!["store".into()],
            redactors: vec!["redactor".into()],
            executors: vec!["mode".into()],
            providers: vec!["api".into()],
            context_policies: vec!["policy".into()],
            external_commands: vec!["ext".into()],
        };
        let manager = Arc::new(PluginManager {
            rows: vec![
                plugin_row("alpha", true, contributions.clone()),
                plugin_row("beta", false, PluginContributionsListing::default()),
            ],
        });
        let surface = Said::over(manager);
        let commands = builtins();
        let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
        plugin
            .run("", &surface, Fake::ready())
            .await
            .expect("the listing runs");
        let said = surface.said();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("| Plugin | State | Contributions | Applies |"),
            "{}",
            said[0]
        );
        assert!(said[0].contains("`alpha` 1.2.3 | enabled |"), "{}", said[0]);
        assert!(said[0].contains("commands: `run`"), "{}", said[0]);
        assert!(
            said[0].contains("hooks: `session.start` (0)"),
            "{}",
            said[0]
        );
        assert!(said[0].contains("prompts: `base` (0)"), "{}", said[0]);
        assert!(said[0].contains("slash: `slash`"), "{}", said[0]);
        assert!(
            said[0].contains("adornments: `banner` (above-left, 0)"),
            "{}",
            said[0]
        );
        assert!(said[0].contains("statuses: `waiting` (3)"), "{}", said[0]);
        assert!(said[0].contains("frontends: `tui`"), "{}", said[0]);
        assert!(said[0].contains("secret stores: `store`"), "{}", said[0]);
        assert!(said[0].contains("redactors: `redactor`"), "{}", said[0]);
        assert!(said[0].contains("executors: `mode`"), "{}", said[0]);
        assert!(said[0].contains("providers: `api`"), "{}", said[0]);
        assert!(
            said[0].contains("context policies: `policy`"),
            "{}",
            said[0]
        );
        assert!(said[0].contains("external: `ext`"), "{}", said[0]);
        assert!(said[0].contains("next session"), "{}", said[0]);
        assert!(
            said[0].contains("`beta` 1.2.3 | disabled | -"),
            "{}",
            said[0]
        );

        plugin
            .run("disable alpha", &surface, Fake::ready())
            .await
            .expect("the disable runs");
        let said = surface.said();
        assert!(said[1].contains("**Plugin `alpha`**"), "{}", said[1]);
        assert!(said[1].contains("disabled"), "{}", said[1]);
        assert!(
            said[1].contains("Config: wrote `/home/me/.servo/config.json`"),
            "{}",
            said[1]
        );
        assert!(said[1].contains("next session"), "{}", said[1]);

        plugin
            .run("enable beta", &surface, Fake::ready())
            .await
            .expect("the enable runs");
        let said = surface.said();
        assert!(said[2].contains("enabled"), "{}", said[2]);
        assert!(said[2].contains("Run `/reload`"), "{}", said[2]);
    }

    /// A manager over a user config: it lists `entries`, answers a `get` with
    /// `value`, answers every write with `change` under the key it was given, or
    /// refuses every config call with `refusal`; either way it remembers the call.
    struct ConfigManager {
        entries: Vec<ConfigEntry>,
        value: Option<serde_json::Value>,
        change: ConfigChange,
        refusal: Option<String>,
        calls: Mutex<Vec<ConfigCall>>,
    }

    /// One config call a manager was asked to make, with what it was handed.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum ConfigCall {
        List,
        Get(String),
        /// A write made for the running session, which is what `/config` must make:
        /// `<plugin>.disabled` is refused for what that session is using.
        Set(String, String),
        Unset(String),
        /// A write that names no session, which the surface must never make.
        PlainSet(String, String),
        PlainUnset(String),
    }

    impl ConfigManager {
        /// A user config that sets nothing, where a write changes the file and
        /// applies after `/reload`.
        fn new() -> Self {
            Self {
                entries: Vec::new(),
                value: None,
                change: written(ConfigApply::Reload),
                refusal: None,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<ConfigCall> {
            self.calls
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        /// Remember `call`, then refuse it when this manager refuses everything.
        fn record(&self, call: ConfigCall) -> Result<()> {
            self.calls
                .lock()
                .expect("the record is not poisoned")
                .push(call);
            match &self.refusal {
                Some(refusal) => Err(Error::Invalid(refusal.clone())),
                None => Ok(()),
            }
        }

        fn changed(&self, key: &str) -> ConfigChange {
            ConfigChange {
                key: key.to_owned(),
                ..self.change.clone()
            }
        }
    }

    #[async_trait]
    impl SessionManager for ConfigManager {
        async fn create(&self, _: CreateOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn resume(&self, _: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager resumes nothing".into()))
        }

        async fn list(&self, _: ListFilter) -> Result<servo_agent_sdk::Listing> {
            Ok(servo_agent_sdk::Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
            Ok(())
        }

        fn config_list(&self) -> Result<Vec<ConfigEntry>> {
            self.record(ConfigCall::List)?;
            Ok(self.entries.clone())
        }

        fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>> {
            self.record(ConfigCall::Get(key.to_owned()))?;
            Ok(self.value.clone())
        }

        fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange> {
            self.record(ConfigCall::PlainSet(key.to_owned(), value.to_owned()))?;
            Ok(self.changed(key))
        }

        fn config_unset(&self, key: &str) -> Result<ConfigChange> {
            self.record(ConfigCall::PlainUnset(key.to_owned()))?;
            Ok(self.changed(key))
        }

        fn config_set_for_session(
            &self,
            _: &Arc<dyn SessionHandle>,
            key: &str,
            value: &str,
        ) -> Result<ConfigChange> {
            self.record(ConfigCall::Set(key.to_owned(), value.to_owned()))?;
            Ok(self.changed(key))
        }

        fn config_unset_for_session(
            &self,
            _: &Arc<dyn SessionHandle>,
            key: &str,
        ) -> Result<ConfigChange> {
            self.record(ConfigCall::Unset(key.to_owned()))?;
            Ok(self.changed(key))
        }
    }

    /// A write that changed the user config at its usual path.
    fn written(apply: ConfigApply) -> ConfigChange {
        ConfigChange {
            key: String::new(),
            config_path: Some("/home/me/.servo/config.json".to_owned()),
            changed: true,
            apply,
        }
    }

    fn entry(key: &str, value: serde_json::Value) -> ConfigEntry {
        ConfigEntry {
            key: key.to_owned(),
            value,
        }
    }

    /// `/help config` says how the command is typed, that it touches the user
    /// config file and no other, that a refused write leaves the file alone, and
    /// that it says when a change applies instead of applying it.
    #[test]
    fn help_for_config_names_the_one_file_it_writes_and_when_a_change_applies() {
        let docs = crate::surface::listed(&builtins());
        let said = explained(&docs, "config");
        assert!(said.starts_with("**`/config [command]`**"), "{said}");
        for promised in [
            "`~/.servo/config.json`",
            "`$SERVO_CONFIG`",
            "never a project `.servo.json`",
            "validated first and refused without touching the file",
            "never applies it to the running session",
            "a quoted key segment holding a space is split",
        ] {
            assert!(said.contains(promised), "{promised}: {said}");
        }
    }

    /// `/config` with nothing after it lists every leaf the user config file
    /// sets: the key as it is typed and the value as compact JSON, both as code.
    #[tokio::test]
    async fn config_lists_each_key_the_user_config_sets_with_its_value() {
        let manager = Arc::new(ConfigManager {
            entries: vec![
                entry("model.default", serde_json::json!("a/b")),
                entry("bash.env_strip", serde_json::json!(["A", "B"])),
                entry(
                    r#"providers.o.models."gpt-4.1".context_window"#,
                    serde_json::json!(1000),
                ),
            ],
            ..ConfigManager::new()
        });
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("", &surface, Fake::ready())
            .await
            .expect("the listing runs");

        assert_eq!(
            surface.said(),
            vec![
                "| Key | Value |\n| - | - |\n\
                 | `model.default` | `\"a/b\"` |\n\
                 | `bash.env_strip` | `[\"A\",\"B\"]` |\n\
                 | `providers.o.models.\"gpt-4.1\".context_window` | `1000` |\n"
                    .to_owned()
            ]
        );
        assert_eq!(manager.calls(), vec![ConfigCall::List]);
    }

    /// `ls` and `list` are other ways to ask for the same listing.
    #[tokio::test]
    async fn config_ls_and_list_list_the_same_keys_as_a_bare_config() {
        let manager = Arc::new(ConfigManager {
            entries: vec![entry("model.default", serde_json::json!("a/b"))],
            ..ConfigManager::new()
        });
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        for args in ["", "ls", "  list  "] {
            config
                .run(args, &surface, Fake::ready())
                .await
                .unwrap_or_else(|error| panic!("`/config {args}` lists: {error}"));
        }

        let said = surface.said();
        assert_eq!(said.len(), 3, "{said:?}");
        assert_eq!(said[1], said[0], "`ls` is the bare listing");
        assert_eq!(said[2], said[0], "`list` is the bare listing");
        assert_eq!(
            manager.calls(),
            vec![ConfigCall::List, ConfigCall::List, ConfigCall::List]
        );
    }

    /// A user config that cannot be read is the command's failure, said in the
    /// manager's words, and no listing is drawn in its place.
    #[tokio::test]
    async fn config_list_surfaces_a_user_config_that_cannot_be_read() {
        let surface = Said::over(Arc::new(ConfigManager {
            refusal: Some("the user config is not valid JSON".to_owned()),
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        let error = config
            .run("ls", &surface, Fake::ready())
            .await
            .expect_err("an unreadable config is an error");

        assert!(
            error
                .to_string()
                .contains("the user config is not valid JSON"),
            "{error}"
        );
        assert!(surface.said().is_empty(), "{:?}", surface.said());
    }

    /// A user config that sets nothing is said in a sentence rather than drawn
    /// as a table with no rows. No path is known from a listing, so none is named.
    #[tokio::test]
    async fn config_list_of_a_user_config_that_sets_nothing_says_so() {
        let surface = Said::over(Arc::new(ConfigManager::new()));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("", &surface, Fake::ready())
            .await
            .expect("an empty listing is not an error");

        assert_eq!(
            surface.said(),
            vec!["The user config sets nothing".to_owned()]
        );
    }

    /// A `|` in a value is part of its cell, not the border after it, so a value
    /// that holds one does not split the row into a third column.
    #[tokio::test]
    async fn config_list_keeps_a_pipe_in_a_value_inside_its_cell() {
        let surface = Said::over(Arc::new(ConfigManager {
            entries: vec![entry("tui.separator", serde_json::json!("a|b"))],
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("", &surface, Fake::ready())
            .await
            .expect("the listing runs");

        let palette = servo_agent_sdk::palette::Palette::new(
            servo_agent_sdk::palette::Theme::dark(),
            true,
            false,
        );
        let said = surface.said();
        let lines = crate::markdown::render(&said[0], 160, crate::markdown::Chrome::new(&palette));
        let rows: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();
        let row = rows
            .iter()
            .find(|row| row.contains("tui.separator"))
            .expect("a row for the key");
        assert!(
            row.contains("\"a|b\""),
            "the value stays whole in its cell: {rows:#?}"
        );
    }

    /// `get` says the value the user config holds at a key, a string as the text
    /// it is rather than with JSON's quotes around it.
    #[tokio::test]
    async fn config_get_says_a_string_value_without_its_quotes() {
        let manager = Arc::new(ConfigManager {
            value: Some(serde_json::json!("a/b")),
            ..ConfigManager::new()
        });
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("get model.default", &surface, Fake::ready())
            .await
            .expect("reading a key is not an error");

        assert_eq!(
            surface.said(),
            vec!["`model.default` is set to `a/b`".to_owned()]
        );
        assert_eq!(
            manager.calls(),
            vec![ConfigCall::Get("model.default".to_owned())]
        );
    }

    /// Any value that is not a string is said as compact JSON, so a list or a
    /// number reads the way it would be typed back to `set`.
    #[tokio::test]
    async fn config_get_says_any_other_value_as_compact_json() {
        let surface = Said::over(Arc::new(ConfigManager {
            value: Some(serde_json::json!({"strip": ["A", "B"], "on": true})),
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("get bash", &surface, Fake::ready())
            .await
            .expect("reading a key is not an error");

        assert_eq!(
            surface.said(),
            vec!["`bash` is set to `{\"on\":true,\"strip\":[\"A\",\"B\"]}`".to_owned()]
        );
    }

    /// A key the user config file does not set is said to be unset there rather
    /// than shown as `null`: the merged config may still give it a value.
    #[tokio::test]
    async fn config_get_of_a_key_the_user_config_does_not_set_says_so() {
        let surface = Said::over(Arc::new(ConfigManager::new()));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("get model.default", &surface, Fake::ready())
            .await
            .expect("an unset key is not an error");

        assert_eq!(
            surface.said(),
            vec!["The user config does not set `model.default`".to_owned()]
        );
    }

    /// A key the manager refuses to read, such as one this build does not
    /// know, is the command's failure in the manager's words.
    #[tokio::test]
    async fn config_get_surfaces_the_managers_refusal() {
        let surface = Said::over(Arc::new(ConfigManager {
            refusal: Some("`nope.key` is not a config key this build reads".to_owned()),
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        let error = config
            .run("get nope.key", &surface, Fake::ready())
            .await
            .expect_err("an unknown key is refused");

        assert!(
            error
                .to_string()
                .contains("`nope.key` is not a config key this build reads"),
            "{error}"
        );
        assert!(surface.said().is_empty(), "{:?}", surface.said());
    }

    /// `set` takes the key as the first word after it and the value as the rest
    /// of the line, so JSON with spaces in it reaches the manager whole.
    #[tokio::test]
    async fn config_set_hands_the_manager_the_key_and_the_rest_of_the_line() {
        let manager = Arc::new(ConfigManager::new());
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run(r#"set bash.env_strip ["A", "B"]"#, &surface, Fake::ready())
            .await
            .expect("setting a key is not an error");

        assert_eq!(
            manager.calls(),
            vec![ConfigCall::Set(
                "bash.env_strip".to_owned(),
                r#"["A", "B"]"#.to_owned()
            )]
        );
    }

    /// The spaces around the key and the value are the line's, not the value's,
    /// while the spaces inside the value are kept as they were typed.
    #[tokio::test]
    async fn config_set_trims_the_value_but_keeps_the_spaces_inside_it() {
        let manager = Arc::new(ConfigManager::new());
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run(
                "  set   model.default    a   spaced  value   ",
                &surface,
                Fake::ready(),
            )
            .await
            .expect("setting a key is not an error");

        assert_eq!(
            manager.calls(),
            vec![ConfigCall::Set(
                "model.default".to_owned(),
                "a   spaced  value".to_owned()
            )]
        );
    }

    /// A write says which file it wrote and when the change applies, and a
    /// change a running session picks up on `/reload` says to run it: the
    /// command itself never reloads the session.
    #[tokio::test]
    async fn a_set_that_applies_after_reload_says_to_run_reload() {
        let surface = Said::over(Arc::new(ConfigManager::new()));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("set model.default a/b", &surface, Fake::ready())
            .await
            .expect("setting a key is not an error");

        assert_eq!(
            surface.said(),
            vec![
                "**Set `model.default`**\n\n\
                 - Config: wrote `/home/me/.servo/config.json`\n\
                 - Applies: after /reload\n\
                 \nRun `/reload` to pick it up in this session."
                    .to_owned()
            ]
        );
        assert!(surface.replaced().is_none(), "the session was not reloaded");
    }

    /// A change only a new session reads says so and names the commands that
    /// open one, rather than offering a `/reload` that would not pick it up.
    #[tokio::test]
    async fn a_set_that_applies_to_the_next_session_says_how_to_open_one() {
        let surface = Said::over(Arc::new(ConfigManager {
            change: written(ConfigApply::NextSession),
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("set tui.bash_verbosity output", &surface, Fake::ready())
            .await
            .expect("setting a key is not an error");

        assert_eq!(
            surface.said(),
            vec![
                "**Set `tui.bash_verbosity`**\n\n\
                 - Config: wrote `/home/me/.servo/config.json`\n\
                 - Applies: next session\n\
                 \nIt applies to the next session (`/new` or `/resume`)."
                    .to_owned()
            ]
        );
    }

    /// A change read once per process says that only a restart picks it up.
    #[tokio::test]
    async fn a_set_that_applies_after_a_restart_says_to_restart() {
        let surface = Said::over(Arc::new(ConfigManager {
            change: written(ConfigApply::Restart),
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("set telemetry.enabled false", &surface, Fake::ready())
            .await
            .expect("setting a key is not an error");

        assert_eq!(
            surface.said(),
            vec![
                "**Set `telemetry.enabled`**\n\n\
                 - Config: wrote `/home/me/.servo/config.json`\n\
                 - Applies: restart\n\
                 \nRestart servo for it to take effect."
                    .to_owned()
            ]
        );
    }

    /// A key that already held the value leaves the file as it was, says so,
    /// and offers no step to pick up a change that did not happen.
    #[tokio::test]
    async fn a_set_that_changed_nothing_says_the_file_was_already_up_to_date() {
        let surface = Said::over(Arc::new(ConfigManager {
            change: ConfigChange {
                changed: false,
                ..written(ConfigApply::Reload)
            },
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("set model.default a/b", &surface, Fake::ready())
            .await
            .expect("setting a key to what it holds is not an error");

        assert_eq!(
            surface.said(),
            vec!["`model.default` already holds that value".to_owned()]
        );
    }

    /// A manager that wrote without reporting where says that no path was
    /// reported rather than naming one it does not have.
    #[tokio::test]
    async fn a_set_with_no_reported_path_says_none_was_reported() {
        let surface = Said::over(Arc::new(ConfigManager {
            change: ConfigChange {
                config_path: None,
                ..written(ConfigApply::Reload)
            },
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("set model.default a/b", &surface, Fake::ready())
            .await
            .expect("setting a key is not an error");

        let said = surface.said();
        assert!(
            said[0].contains("\n- Config: no path was reported\n"),
            "{said:?}"
        );
    }

    /// A value the user config would not validate with is refused in the
    /// manager's words, and nothing is reported as written.
    #[tokio::test]
    async fn config_set_surfaces_a_value_the_manager_refuses() {
        let surface = Said::over(Arc::new(ConfigManager {
            refusal: Some("`sandbox.mode` must be a string; the file was not changed".to_owned()),
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        let error = config
            .run("set sandbox.mode 42", &surface, Fake::ready())
            .await
            .expect_err("an invalid value is refused");

        assert!(
            error
                .to_string()
                .contains("`sandbox.mode` must be a string; the file was not changed"),
            "{error}"
        );
        assert!(surface.said().is_empty(), "{:?}", surface.said());
    }

    /// `unset` removes the key from the user config and reports the write the
    /// way `set` does.
    #[tokio::test]
    async fn config_unset_removes_the_key_and_says_when_that_applies() {
        let manager = Arc::new(ConfigManager::new());
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("unset model.default", &surface, Fake::ready())
            .await
            .expect("removing a key is not an error");

        assert_eq!(
            manager.calls(),
            vec![ConfigCall::Unset("model.default".to_owned())]
        );
        assert_eq!(
            surface.said(),
            vec![
                "**Removed `model.default`**\n\n\
                 - Config: wrote `/home/me/.servo/config.json`\n\
                 - Applies: after /reload\n\
                 \nRun `/reload` to pick it up in this session."
                    .to_owned()
            ]
        );
    }

    /// Removing a key the user config did not set changes nothing, and the
    /// report says the key was not set rather than offering a step to apply it.
    #[tokio::test]
    async fn config_unset_of_a_key_that_was_not_set_says_so() {
        let surface = Said::over(Arc::new(ConfigManager {
            change: ConfigChange {
                changed: false,
                ..written(ConfigApply::NextSession)
            },
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("unset tui.bash_verbosity", &surface, Fake::ready())
            .await
            .expect("removing an unset key is not an error");

        assert_eq!(
            surface.said(),
            vec!["`tui.bash_verbosity` was not set".to_owned()]
        );
    }

    /// A removal the user config would not validate without is refused in the
    /// manager's words, and nothing is reported as written.
    #[tokio::test]
    async fn config_unset_surfaces_a_removal_the_manager_refuses() {
        let surface = Said::over(Arc::new(ConfigManager {
            refusal: Some("`nope.key` is not a config key this build reads".to_owned()),
            ..ConfigManager::new()
        }));
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        let error = config
            .run("unset nope.key", &surface, Fake::ready())
            .await
            .expect_err("an unknown key is refused");

        assert!(
            error
                .to_string()
                .contains("`nope.key` is not a config key this build reads"),
            "{error}"
        );
        assert!(surface.said().is_empty(), "{:?}", surface.said());
    }

    /// A write only touches the file and says when it applies, so it is not
    /// held back by a turn in flight the way `/model` is.
    #[tokio::test]
    async fn config_set_writes_while_a_turn_is_running() {
        let manager = Arc::new(ConfigManager::new());
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        config
            .run("set model.default a/b", &surface, Fake::mid_turn())
            .await
            .expect("a running turn does not refuse a write");

        assert_eq!(
            manager.calls(),
            vec![ConfigCall::Set(
                "model.default".to_owned(),
                "a/b".to_owned()
            )]
        );
        assert!(
            surface.said()[0].starts_with("**Set `model.default`**"),
            "{:?}",
            surface.said()
        );
    }

    /// A line the command cannot read is refused with the ways it can be said,
    /// before the user config is read or written.
    #[tokio::test]
    async fn config_refuses_a_line_it_cannot_read_with_its_usage() {
        let manager = Arc::new(ConfigManager::new());
        let surface = Said::over(manager.clone());
        let commands = builtins();
        let config = named(&commands, "config").expect("`/config` is a command");

        for args in [
            "frob",
            "get",
            "get a b",
            "set",
            "set k",
            "set k   ",
            "unset",
            "unset a b",
            "ls extra",
        ] {
            let error = config
                .run(args, &surface, Fake::ready())
                .await
                .expect_err("a line the command cannot read is refused");
            assert!(
                error
                    .to_string()
                    .contains("usage: `/config`, `/config ls`, `/config get <key>`"),
                "`/config {args}`: {error}"
            );
        }
        assert_eq!(manager.calls(), Vec::new(), "the user config was not asked");
        assert!(surface.said().is_empty(), "{:?}", surface.said());
    }

    /// F105/S377: `list` is `ls` spelled the other way, so it prints the same table.
    #[tokio::test]
    async fn plugin_list_prints_what_plugin_ls_prints() {
        let manager = Arc::new(PluginManager {
            rows: vec![plugin_row(
                "alpha",
                true,
                PluginContributionsListing::default(),
            )],
        });
        let commands = builtins();
        let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
        let mut said = Vec::new();
        for args in ["", "ls", "list"] {
            let surface = Said::over(manager.clone());
            plugin
                .run(args, &surface, Fake::ready())
                .await
                .expect("the listing runs");
            said.push(surface.said());
        }
        assert!(said[0][0].contains("`alpha` 1.2.3 | enabled |"), "{said:?}");
        assert_eq!(said[1], said[0], "`ls` is the bare command");
        assert_eq!(said[2], said[0], "`list` is `ls`");
    }

    /// The alias is listed where `/help <name>` explains the command, not only
    /// accepted: a spelling nobody can find is a hidden one.
    #[test]
    fn help_names_list_on_each_command_that_lists() {
        let docs = crate::surface::listed(&builtins());
        for name in ["plugin", "permissions", "config"] {
            assert!(
                explained(&docs, name).contains("`list`"),
                "`/help {name}` names `list`: {}",
                explained(&docs, name)
            );
        }
    }

    #[tokio::test]
    async fn plugin_refuses_bad_usage_and_an_unknown_plugin() {
        let surface = Said::over(Arc::new(PluginManager { rows: Vec::new() }));
        let commands = builtins();
        let plugin = named(&commands, "plugin").expect("`/plugin` is a command");
        let error = plugin
            .run("bogus", &surface, Fake::ready())
            .await
            .expect_err("bad usage");
        assert!(error.to_string().contains("usage: `/plugin`"), "{error}");
        assert!(error.to_string().contains("(or `list`)"), "{error}");
        let error = plugin
            .run("enable missing", &surface, Fake::ready())
            .await
            .expect_err("unknown plugin");
        assert!(
            error.to_string().contains("no plugin named `missing`"),
            "{error}"
        );
    }

    /// A manager over the themes a test lists: it loads a built-in by name, loads a
    /// user theme that has no error as the dark theme with a recognisable accent,
    /// and remembers every config write it is asked to make.
    struct ThemeManager {
        list: ThemeList,
        refusal: Option<String>,
        writes: Mutex<Vec<(String, String)>>,
    }

    impl ThemeManager {
        fn new() -> Self {
            Self {
                list: ThemeList {
                    entries: Theme::BUILTIN
                        .iter()
                        .map(|name| servo_agent_sdk::ThemeEntry {
                            name: (*name).to_owned(),
                            path: None,
                            error: None,
                        })
                        .collect(),
                    overridden_by: None,
                },
                refusal: None,
                writes: Mutex::new(Vec::new()),
            }
        }

        fn with_user(mut self, name: &str, error: Option<&str>) -> Self {
            self.list.entries.push(servo_agent_sdk::ThemeEntry {
                name: name.to_owned(),
                path: Some(std::path::PathBuf::from(format!("/themes/{name}.json"))),
                error: error.map(str::to_owned),
            });
            self
        }

        fn writes(&self) -> Vec<(String, String)> {
            self.writes
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }
    }

    #[async_trait]
    impl SessionManager for ThemeManager {
        async fn create(&self, _: CreateOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn resume(&self, _: ResumeOpts) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager resumes nothing".into()))
        }

        async fn list(&self, _: ListFilter) -> Result<servo_agent_sdk::Listing> {
            Ok(servo_agent_sdk::Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
            Ok(())
        }

        fn themes(&self) -> Result<ThemeList> {
            Ok(self.list.clone())
        }

        fn theme(&self, name: &str) -> Result<Theme> {
            match Theme::builtin(name) {
                Some(theme) => Ok(theme),
                None if self.list.entries.iter().any(|entry| entry.name == name) => {
                    Ok(Theme::dark()
                        .named(name)
                        .with_role(servo_agent_sdk::palette::Role::Accent, (1, 2, 3)))
                }
                None => Err(Error::Invalid(format!("no theme is named `{name}`"))),
            }
        }

        fn config_set_for_session(
            &self,
            _: &Arc<dyn SessionHandle>,
            key: &str,
            value: &str,
        ) -> Result<ConfigChange> {
            self.writes
                .lock()
                .expect("the record is not poisoned")
                .push((key.to_owned(), value.to_owned()));
            match &self.refusal {
                Some(refusal) => Err(Error::Other(refusal.clone())),
                None => Ok(written(ConfigApply::Restart)),
            }
        }
    }

    /// A surface that draws in a theme: it remembers the name of every theme it
    /// was handed, in order, and when asked to choose it moves the cursor over the
    /// rows in `walk`, previewing each, before taking `then`.
    struct Themed {
        manager: Arc<ThemeManager>,
        theme: Mutex<Theme>,
        shown: Mutex<Vec<String>>,
        said: Mutex<Vec<String>>,
        walk: Vec<usize>,
        then: Option<usize>,
        refuse_theme: bool,
        offered: Mutex<Option<(Vec<PickItem>, usize)>>,
    }

    impl Themed {
        fn over(manager: ThemeManager) -> Self {
            Self {
                manager: Arc::new(manager),
                theme: Mutex::new(Theme::dark()),
                shown: Mutex::new(Vec::new()),
                said: Mutex::new(Vec::new()),
                walk: Vec::new(),
                then: None,
                refuse_theme: false,
                offered: Mutex::new(None),
            }
        }

        fn choosing(mut self, walk: &[usize], then: Option<usize>) -> Self {
            self.walk = walk.to_vec();
            self.then = then;
            self
        }

        fn shown(&self) -> Vec<String> {
            self.shown
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn said(&self) -> Vec<String> {
            self.said
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn now(&self) -> String {
            self.theme
                .lock()
                .expect("the record is not poisoned")
                .name()
                .to_owned()
        }
    }

    #[async_trait]
    impl FrontendServices for Themed {
        fn print(&self, markdown: &str) {
            self.said
                .lock()
                .expect("the record is not poisoned")
                .push(markdown.to_owned());
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(None)
        }

        async fn pick_previewing(
            &self,
            _: &str,
            items: Vec<PickItem>,
            start: usize,
            preview: &(dyn Fn(usize) + Send + Sync),
        ) -> Result<Option<usize>> {
            *self.offered.lock().expect("the record is not poisoned") = Some((items, start));
            for row in &self.walk {
                preview(*row);
            }
            Ok(self.then)
        }

        fn theme(&self) -> Theme {
            self.theme
                .lock()
                .expect("the record is not poisoned")
                .clone()
        }

        fn set_theme(&self, theme: Theme) -> Result<()> {
            if self.refuse_theme {
                return Err(Error::Other("the screen is gone".to_owned()));
            }
            self.shown
                .lock()
                .expect("the record is not poisoned")
                .push(theme.name().to_owned());
            *self.theme.lock().expect("the record is not poisoned") = theme;
            Ok(())
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            self.manager.clone()
        }

        async fn switch_to(&self, _: Arc<dyn SessionHandle>) -> Result<()> {
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            Vec::new()
        }

        fn quit(&self) {}
    }

    async fn theme_command(surface: &Themed, args: &str) {
        let commands = builtins();
        named(&commands, "theme")
            .expect("`/theme` is a command")
            .run(args, surface, Fake::ready())
            .await
            .expect("`/theme` answers rather than failing");
    }

    /// A name is saved to the user config as a JSON string and drawn at once; the
    /// words say which theme it is now.
    #[tokio::test]
    async fn theme_with_a_name_saves_it_and_draws_in_it() {
        let surface = Themed::over(ThemeManager::new());
        theme_command(&surface, "light-high-contrast").await;
        assert_eq!(
            surface.manager.writes(),
            vec![("theme".to_owned(), "\"light-high-contrast\"".to_owned())]
        );
        assert_eq!(surface.shown(), ["light-high-contrast"]);
        assert_eq!(surface.said(), ["The theme is now `light-high-contrast`"]);
    }

    /// A theme named only by digits would be written as a number if it were
    /// handed over as bare text, and the config would then refuse it.
    #[tokio::test]
    async fn theme_writes_a_name_of_digits_as_a_string() {
        let surface = Themed::over(ThemeManager::new().with_user("2024", None));
        theme_command(&surface, "2024").await;
        assert_eq!(
            surface.manager.writes(),
            vec![("theme".to_owned(), "\"2024\"".to_owned())]
        );
        assert_eq!(surface.now(), "2024");
    }

    /// Anything that is not a theme is refused with the names that are, and
    /// nothing is written or drawn.
    #[tokio::test]
    async fn theme_with_an_unknown_name_changes_nothing_and_lists_the_themes() {
        let surface = Themed::over(ThemeManager::new().with_user("dusk", None));
        for name in ["solarized", "Dark", "../dark"] {
            theme_command(&surface, name).await;
        }
        assert!(surface.manager.writes().is_empty());
        assert!(surface.shown().is_empty());
        assert_eq!(surface.now(), "dark");
        for said in surface.said() {
            assert!(said.starts_with("No theme is named `"), "{said}");
            assert!(
                said.ends_with(
                    "The themes are `dark`, `light`, `dark-high-contrast`, \
                     `light-high-contrast`, `ansi`, `dusk`"
                ),
                "{said}"
            );
        }
    }

    /// A user theme whose file does not load is listed, but it cannot be chosen.
    #[tokio::test]
    async fn theme_refuses_a_file_that_does_not_load() {
        let surface = Themed::over(
            ThemeManager::new().with_user("broken", Some("sets accent to `red`, not #rrggbb")),
        );
        theme_command(&surface, "broken").await;
        assert!(surface.manager.writes().is_empty());
        assert!(surface.shown().is_empty());
        assert_eq!(
            surface.said(),
            ["The theme `broken` cannot be used: sets accent to `red`, not #rrggbb"]
        );
    }

    /// The save comes first: a config that cannot be written leaves the screen as
    /// it was, so the colours never say something the file does not.
    #[tokio::test]
    async fn theme_that_cannot_be_saved_is_not_drawn() {
        let mut manager = ThemeManager::new();
        manager.refusal = Some("the file is read-only".to_owned());
        let surface = Themed::over(manager);
        theme_command(&surface, "light").await;
        assert!(surface.shown().is_empty());
        assert_eq!(surface.now(), "dark");
        assert_eq!(
            surface.said(),
            ["The theme could not be saved: the file is read-only"]
        );
    }

    /// A surface with nothing to redraw says so rather than claiming the theme
    /// applied.
    #[tokio::test]
    async fn theme_a_surface_cannot_draw_is_reported() {
        let mut surface = Themed::over(ThemeManager::new());
        surface.refuse_theme = true;
        theme_command(&surface, "light").await;
        assert_eq!(
            surface.said(),
            ["The theme could not be applied: the screen is gone"]
        );
    }

    /// A theme the environment or `-c` selects outranks the saved one at the next
    /// start, which a person who just saved it would otherwise not expect.
    #[tokio::test]
    async fn theme_says_when_something_outranks_the_saved_theme() {
        let mut manager = ThemeManager::new();
        manager.list.overridden_by = Some("SERVO_THEME".to_owned());
        let surface = Themed::over(manager);
        theme_command(&surface, "light").await;
        let said = surface.said();
        assert!(
            said[0].starts_with("The theme is now `light`\n\n"),
            "{said:?}"
        );
        assert!(
            said[0].contains("`SERVO_THEME` outranks the saved theme"),
            "{said:?}"
        );
        assert_eq!(surface.manager.writes().len(), 1, "it is still saved");
    }

    /// With no name the list opens on the theme in use, marks it and a person's
    /// own files, and shows each theme as the cursor reaches it. Enter on a row
    /// saves it and leaves it on the screen.
    #[tokio::test]
    async fn theme_with_no_name_previews_each_row_and_keeps_the_one_taken() {
        let surface =
            Themed::over(ThemeManager::new().with_user("dusk", None)).choosing(&[1, 2, 5], Some(5));
        theme_command(&surface, "").await;
        let (items, start) = surface
            .offered
            .lock()
            .expect("the record is not poisoned")
            .clone()
            .expect("the list was offered");
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "dark",
                "light",
                "dark-high-contrast",
                "light-high-contrast",
                "ansi",
                "dusk"
            ]
        );
        assert_eq!(start, 0, "it opens on the theme in use");
        assert_eq!(items[0].trailing.as_deref(), Some("in use"));
        assert_eq!(items[5].trailing.as_deref(), Some("yours"));
        assert_eq!(items[1].trailing, None);
        assert_eq!(
            surface.shown(),
            ["light", "dark-high-contrast", "dusk", "dusk"],
            "each row the cursor reached, then the one taken"
        );
        assert_eq!(
            surface.manager.writes(),
            vec![("theme".to_owned(), "\"dusk\"".to_owned())]
        );
        assert_eq!(surface.now(), "dusk");
        assert_eq!(surface.said(), ["The theme is now `dusk`"]);
    }

    /// The list opens on the theme that is in use now, which a `/theme` earlier in
    /// the session may have changed from the one config names.
    #[tokio::test]
    async fn theme_list_opens_on_the_theme_in_use() {
        let surface = Themed::over(ThemeManager::new());
        *surface.theme.lock().expect("the record is not poisoned") =
            Theme::builtin("ansi").expect("a built-in");
        theme_command(&surface, "").await;
        let (items, start) = surface
            .offered
            .lock()
            .expect("the record is not poisoned")
            .clone()
            .expect("the list was offered");
        assert_eq!(start, 4);
        assert_eq!(items[4].trailing.as_deref(), Some("in use"));
    }

    /// Esc puts back the theme the list was opened on and saves nothing, however
    /// far the cursor went.
    #[tokio::test]
    async fn theme_list_backed_out_of_restores_the_original_and_writes_nothing() {
        let surface = Themed::over(ThemeManager::new()).choosing(&[1, 2], None);
        theme_command(&surface, "").await;
        assert_eq!(surface.shown(), ["light", "dark-high-contrast", "dark"]);
        assert_eq!(surface.now(), "dark");
        assert!(surface.manager.writes().is_empty());
        assert!(surface.said().is_empty(), "backing out says nothing");
    }

    /// A file shadowed by a built-in of the same name is listed, but it is not the
    /// theme in use and the list does not open on it.
    #[tokio::test]
    async fn theme_list_marks_the_built_in_in_use_and_not_the_file_it_shadows() {
        let surface = Themed::over(ThemeManager::new().with_user(
            "dark",
            Some("shadowed by the built-in theme of the same name"),
        ));
        theme_command(&surface, "").await;
        let (items, start) = surface
            .offered
            .lock()
            .expect("the record is not poisoned")
            .clone()
            .expect("the list was offered");
        assert_eq!(start, 0);
        assert_eq!(items[0].trailing.as_deref(), Some("in use"));
        assert_eq!(items[5].label, "dark");
        assert_eq!(items[5].trailing.as_deref(), Some("yours"));
        assert!(
            items[5].detail.is_some(),
            "the row says why it cannot be used"
        );
    }

    /// Taking the shadowed file's row is refused, although its name is a built-in's:
    /// Enter on a row that says it cannot be used changes and writes nothing.
    #[tokio::test]
    async fn theme_list_taking_a_shadowed_row_refuses_it_and_writes_nothing() {
        let surface = Themed::over(ThemeManager::new().with_user(
            "dark",
            Some("shadowed by the built-in theme of the same name"),
        ))
        .choosing(&[], Some(5));
        *surface.theme.lock().expect("the record is not poisoned") =
            Theme::builtin("light").expect("a built-in");
        theme_command(&surface, "").await;
        assert_eq!(surface.now(), "light", "the theme in use stays");
        assert!(surface.manager.writes().is_empty());
        assert_eq!(
            surface.said(),
            ["The theme `dark` cannot be used: shadowed by the built-in theme of the same name"]
        );
    }

    /// A row that cannot be used shows the theme in use while the cursor is on
    /// it, not whichever theme the cursor passed over before it.
    #[tokio::test]
    async fn theme_list_row_with_an_error_previews_the_original() {
        let surface = Themed::over(ThemeManager::new().with_user("broken", Some("no extends")))
            .choosing(&[1, 5], None);
        theme_command(&surface, "").await;
        assert_eq!(surface.shown(), ["light", "dark", "dark"]);
        let (items, _) = surface
            .offered
            .lock()
            .expect("the record is not poisoned")
            .clone()
            .expect("the list was offered");
        assert_eq!(
            items[5].detail.as_deref(),
            Some("Cannot be used: no extends")
        );
    }

    /// Taking a row that cannot be used puts the original back and says why.
    #[tokio::test]
    async fn theme_list_taking_a_broken_row_restores_the_original() {
        let surface = Themed::over(ThemeManager::new().with_user("broken", Some("no extends")))
            .choosing(&[1], Some(5));
        theme_command(&surface, "").await;
        assert_eq!(surface.now(), "dark");
        assert!(surface.manager.writes().is_empty());
        assert_eq!(
            surface.said(),
            ["The theme `broken` cannot be used: no extends"]
        );
    }

    /// A save that fails after the person took a row puts the original back: the
    /// preview was never a promise.
    #[tokio::test]
    async fn theme_list_that_cannot_save_restores_the_original() {
        let mut manager = ThemeManager::new();
        manager.refusal = Some("the file is read-only".to_owned());
        let surface = Themed::over(manager).choosing(&[1], Some(1));
        theme_command(&surface, "").await;
        assert_eq!(surface.now(), "dark");
        assert_eq!(
            surface.said(),
            ["The theme could not be saved: the file is read-only"]
        );
    }
}
