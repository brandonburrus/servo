//! The slash commands the terminal surface contributes.
//!
//! They are written against [`FrontendServices`] rather than against this
//! crate, so the same `/model` runs in a surface that draws its transcript with
//! another toolkit. Registration is the plugin's job; this is only the list.

use servo_agent_sdk::{NewSession, StoredSession, SwitchTo};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalRecord, ApprovalReport, BuildInfo, CommandDoc,
    Completion, ConfigAdmin, ConfigApply, ConfigChange, ConfigEntry, Error, ForkOpts,
    FrontendServices, InspectedMessage, Inspection, ListFilter, NetworkGrant, NoticeKind, Page,
    PagePart, PageRow, PickItem, PluginApply, PluginContributionsListing, PluginListing,
    PluginToggle, PromptReport, PromptSection, PromptSize, ReasoningInfo, Result, SessionHandle,
    SessionMeta, SlashCommand, SlashCommandEntry, ThemeList, TurnReason, Warning,
};

use crate::clipboard::{self, Copied};
use crate::frontend::here;
use crate::keymap::{Key, KeyAction};
use crate::list;
use crate::resume::{self, Named};
use crate::seen;
use crate::view::{MARK, plain_feedback};

/// The commands this surface contributes, in the order `/help` lists them.
pub(crate) fn builtins() -> Vec<Arc<SlashCommandEntry>> {
    builtins_with(None)
}

/// The builtins with the host's build facts, which `/changelog` reports.
pub(crate) fn builtins_with(build_info: Option<BuildInfo>) -> Vec<Arc<SlashCommandEntry>> {
    fn ordinary<T: SlashCommand + 'static>(command: T) -> Arc<SlashCommandEntry> {
        Arc::new(SlashCommandEntry::ordinary(Arc::new(command)))
    }
    vec![
        ordinary(New),
        ordinary(Resume),
        ordinary(Fork),
        ordinary(Rename),
        ordinary(Copy),
        ordinary(Model),
        ordinary(SystemPrompt),
        ordinary(Inspect),
        ordinary(Effort),
        ordinary(Plugin),
        ordinary(Permissions),
        ordinary(Sandbox),
        ordinary(Themes),
        ordinary(Keybinds),
        ordinary(Config),
        ordinary(Changelog::new(build_info)),
        ordinary(Reload),
        ordinary(Help),
        ordinary(Quit),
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

    async fn completions(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        help_completions(&services.slash_docs(), args)
    }

    fn details(&self) -> &str {
        "Lists every command this build has, or explains one.\n\n\
         - `/help` lists the commands, then the shortcuts and their default keys\n\
         - `/help <command>` or `/<command> --help` explains one, by any of its spellings\n\
         - `/help <command> <subcommand>` or `/help /<command> <subcommand>` explains a subcommand\n\
         - A skill shows its metadata and reference files"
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
const LISTED: [&str; 26] = [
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
    "agents",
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

/// The command path, such as `jobs logs`, whose help a line asks for with `--help`
/// or `-h`, or `None` when the line is the command's own.
///
/// The flag counts only where a subcommand could stand: right after the command's
/// name and any subcommand names. Further along it is part of the text, so
/// `/btw what does --help do` still reaches the model.
pub(crate) fn help_path(docs: &[CommandDoc], name: &str, args: &str) -> Option<String> {
    let named = |doc: &CommandDoc, word: &str| {
        doc.name == word || doc.aliases.iter().any(|alias| alias == word)
    };
    let mut doc = docs.iter().find(|doc| named(doc, name))?;
    let mut path = doc.name.clone();
    for word in args.split_whitespace() {
        if matches!(word, "--help" | "-h") {
            return Some(path);
        }
        doc = doc.subcommands.iter().find(|sub| named(sub, word))?;
        path.push(' ');
        path.push_str(&doc.name);
    }
    None
}

/// The commands and subcommands `/help` can explain that start as `typed` does,
/// in the order they are registered.
fn help_completions(docs: &[CommandDoc], typed: &str) -> Vec<Completion> {
    let typed = typed.trim_start_matches('/').to_lowercase();
    let (path, last) = typed.rsplit_once(' ').unwrap_or(("", &typed));
    let starts = |doc: &CommandDoc| {
        doc.name.starts_with(last) || doc.aliases.iter().any(|alias| alias.starts_with(last))
    };
    let mut level = docs;
    let mut above = String::new();
    for word in path.split_whitespace() {
        let Some(doc) = level
            .iter()
            .find(|doc| doc.name == word || doc.aliases.iter().any(|alias| alias == word))
        else {
            return Vec::new();
        };
        level = &doc.subcommands;
        above.push_str(&doc.name);
        above.push(' ');
    }
    level
        .iter()
        .filter(|doc| starts(doc))
        .map(|doc| Completion::new(format!("{above}{}", doc.name), doc.summary.clone()))
        .collect()
}

/// The page `/help <path>` prints in this terminal.
pub(crate) fn help_page(docs: &[CommandDoc], path: &str) -> String {
    explained_at(docs, path, terminal_width())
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
        seen::refused();
        return format!("There is no command named /{wanted}; /help lists the ones this build has");
    };
    let Some(top) = docs
        .iter()
        .find(|doc| doc.name == *first || doc.aliases.contains(first))
    else {
        seen::refused();
        return format!("There is no command named /{wanted}; /help lists the ones this build has");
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
            seen::refused();
            return format!(
                "There is no subcommand named {shown}; /help {parent_path} lists the ones it has"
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
    fn aliases(&self) -> Vec<&str> {
        vec!["clear"]
    }

    fn summary(&self) -> &str {
        "Start a fresh session in this directory and switch to it"
    }

    fn details(&self) -> &str {
        "Starts a session with a log of its own in this directory.\n\n\
         - Nothing is carried over: the model starts from an empty conversation\n\
         - The session you leave is kept and named on the new screen, so `/resume` brings it back"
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
        // Where the session works, which a worktree or a resume can move away from
        // where the surface was started.
        let dir = session.cwd().map_or_else(here, Ok)?;
        services
            .switch_to(SwitchTo::New(NewSession::default().with_cwd(dir)))
            .await?;
        if let Some(id) = previous {
            services.notice(
                NoticeKind::Feedback,
                &format!("The previous session is {id}; /resume {id} opens it again."),
            );
        }
        Ok(())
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
        "Copies the model's last reply as Markdown.\n\n\
         - `/copy 2` copies the reply of the turn before, and a higher number goes further back\n\
         - Uses this machine's clipboard tool, or asks the terminal over `ssh` or without one\n\
         - A terminal that does not allow that ignores the request without saying so"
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
                        "/copy takes the number of a reply counting back from the newest, \
                         such as /copy 2, and not {number}"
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
        let copied = clipboard::copy(&text).await.map_err(Error::Other)?;
        seen::done();
        match copied {
            Copied::Tool(program) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("Copied the reply, {size} characters, with {program}.{left_out}"),
                );
            }
            Copied::Terminal => services.notice(
                NoticeKind::Feedback,
                &format!(
                    "Asked the terminal to copy the reply, {size} characters. Nothing says it \
                 did: a terminal that does not allow it ignores the request.{left_out}"
                ),
            ),
        }
        Ok(())
    }
}

/// `/resume`: a session this repository already ran.
struct Resume;

#[async_trait]
impl SlashCommand for Resume {
    fn name(&self) -> &str {
        "resume"
    }

    fn summary(&self) -> &str {
        "Open a session already run in this repository"
    }

    async fn completions(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let Ok(here) = here() else {
            return Vec::new();
        };
        let Ok(stored) = Stored::of(services, &here, session.id().as_str()).await else {
            return Vec::new();
        };
        resume::offered(&stored.entries, args)
            .into_iter()
            .map(|meta| {
                Completion::new(meta.id.to_string(), stored.detail(meta))
                    .with_label(pick_label(meta))
            })
            .collect()
    }

    fn usage(&self) -> &str {
        "[title | session-id]"
    }

    fn details(&self) -> &str {
        "Opens an earlier session of this repository, its worktrees included.\n\n\
         - With no argument, pick from the list, newest first\n\
         - With words from a title, open the one session they match, or pick among several\n\
         - With an id, or a prefix only one session has, open it directly\n\
         - A session runs where it ran before, in its own worktree\n\
         - Outside a repository, only this directory's sessions are listed\n\
         - A session another process is writing is reported, not opened"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let stored = Stored::of(services, &here()?, session.id().as_str()).await?;
        let line = args.trim();
        let chosen = match line {
            "" => stored.pick(services, stored.all()).await?,
            _ => match resume::named(&stored.entries, line) {
                Named::Id(id) => Some(id.to_owned()),
                Named::Several(matched) => stored.pick(services, matched).await?,
                Named::Nothing => {
                    services.notice(
                        NoticeKind::Feedback,
                        &format!("No session's title matches `{line}`"),
                    );
                    stored.pick(services, stored.all()).await?
                }
            },
        };
        let Some(id) = chosen else {
            return Ok(());
        };
        match services
            .switch_to(SwitchTo::Stored(StoredSession::new(id)))
            .await
        {
            Ok(_) => Ok(()),
            // Another process is writing this session, so this one cannot be
            // shown instead: the person is told which process to go back to.
            Err(error @ Error::Locked(_)) => {
                services.notice(NoticeKind::Feedback, &format!("{error}"));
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
        "Copies this session up to a finished turn and switches to the copy.\n\n\
         - With no argument, the copy ends on the latest finished turn\n\
         - With a number, on that turn, counting from 1\n\
         - A change made after that turn and before the next message comes along, such as a model switch or a compaction\n\
         - This session is unchanged, and `/resume` with its id returns to it\n\
         - Refused while a turn is running"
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
                    services.notice(NoticeKind::Feedback,
                        "/fork takes a turn counted from 1, or nothing for the latest finished turn",
                    );
                    return Ok(());
                }
            },
        };
        // Switching to the fork closes this session, and closing it mid-turn
        // would interrupt the turn; the person decides that with Esc.
        if running(&*session).await {
            services.notice(
                NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then fork",
            );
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
            services.notice(
                NoticeKind::Feedback,
                "This session has no finished turn to fork",
            );
            return Ok(());
        }

        // Read before anything is made: a working directory that is gone would fail
        // the resume after the fork is stored, and the fork would be left with
        // nothing said about it.
        here()?;
        let source = session.id();
        let opts = ForkOpts::new(source.to_string());
        let opts = match turn {
            Some(turn) => opts.at(turn),
            None => opts,
        };
        let manager = services.sessions();
        let forked = manager.fork(opts).await?;
        let said = format!(
            "Forked {source} at turn {}{} into {}",
            forked.from.turn,
            ended(forked.reason),
            forked.id
        );
        let to = SwitchTo::Stored(StoredSession::new(forked.id.to_string()));
        match services.switch_to(to).await {
            Ok(_) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}; /resume {source} goes back to the source"),
                );
                Ok(())
            }
            // The fork is stored whatever happened to the resume, so it is named
            // rather than lost behind the error.
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}, but it could not be opened: {error}"),
                );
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
        _ => "",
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
        "Names this session for `/resume` and `servo session ls`.\n\n\
         - Takes the place of the first line of the first message, and survives a resume\n\
         - One line, trimmed and cut to 60 characters; naming again replaces it\n\
         - Works while a turn is running\n\
         - A session with no first message yet has no log to name"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let name = args.trim();
        if name.is_empty() {
            services.notice(
                NoticeKind::Feedback,
                "/rename takes the name to give this session: /rename <name>",
            );
            return Ok(());
        }
        // A name is a record in the log, not a turn, so it is not held back for
        // the running one: a person names a session while it works.
        match session.rename(name).await {
            Ok(()) => {
                seen::done();
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The session is now named {name}"),
                );
            }
            Err(error) => services.notice(
                NoticeKind::Feedback,
                &format!("The session could not be renamed: {error}"),
            ),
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
        "Reports who is asked when the sandbox refuses a command.\n\n\
         - Shows the headless policy and every rerun this session was allowed, with what each could reach\n\
         - Each grant covered one run\n\
         - Read-only; `ls` and `list` report the same"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "Show the approval policy and what has been granted")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, /permissions does the same."),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !matches!(args.trim(), "" | "ls" | "list") {
            services.notice(
                NoticeKind::Feedback,
                "/permissions takes nothing, ls, or list. It changes nothing.",
            );
            return Ok(());
        }
        let Some(report) = session.approval_report() else {
            // An answer to what was asked, as each readout below is.
            seen::done();
            services.notice(
                NoticeKind::Feedback,
                "This session has no approval policy to report.",
            );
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
    let roots = if report.roots.is_empty() {
        "none".to_owned()
    } else {
        report
            .roots
            .iter()
            .map(|root| format!("`{}`", root.display()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(text, "| Headless write roots | {roots} |");
    let hosts = if report.hosts.is_empty() {
        "none".to_owned()
    } else {
        report
            .hosts
            .iter()
            .map(|host| format!("`{host}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let _ = writeln!(text, "| Headless hosts | {hosts} |");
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
                    .map(|path| format!("write {path}"))
                    .collect();
                match &grant.network {
                    Some(NetworkGrant::Open) => parts.push("network access".to_owned()),
                    Some(NetworkGrant::Hosts(hosts)) => {
                        parts.extend(hosts.iter().map(|host| format!("connect to {host}")));
                    }
                    None => {}
                    _ => {}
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
        "Reports how commands are contained.\n\n\
         - The executor, whether commands are sandboxed, and the network policy\n\
         - The writable and protected paths\n\
         - Whether hosted plugin commands run outside containment\n\
         - Read-only, with no arguments"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let Some(posture) = session.sandbox() else {
            seen::done();
            services.notice(
                NoticeKind::Feedback,
                "This session has no sandbox posture to report.",
            );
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
            .page(Page::parts("System prompt", prompt_page(&report)))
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
        "Opens a table of every message this session has committed.\n\n\
         - Each row has its id, author, estimated size, source record, and the commands it ran\n\
         - Opening a message shows every record about it as the log stores it, with nothing cut\n\
         - Read-only, with no arguments, and a running turn carries on"
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let inspection = session.inspect().await?;
        if inspection.messages.is_empty() {
            seen::done();
            services.notice(NoticeKind::Feedback, "This session has no messages yet");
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
fn pieces<'a>(text: &'a str, sections: &'a [PromptSection]) -> Vec<(Option<&'a str>, &'a str)> {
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

/// The stored sessions `/resume` chooses among: those of every checkout of the
/// repository it is typed in, or those of the directory itself outside one.
struct Stored {
    entries: Vec<SessionMeta>,
    warnings: Vec<Warning>,
    checkouts: Vec<PathBuf>,
    /// The checkout the line was typed in, which a row does not need to name.
    here: Option<PathBuf>,
}

impl Stored {
    /// `current` is the session on screen, which there is nothing to switch to.
    async fn of(services: &dyn FrontendServices, here: &Path, current: &str) -> Result<Self> {
        let checkouts = resume::checkouts(here);
        let filter = match checkouts.is_empty() {
            true => ListFilter::in_dir(here),
            // The manager filters by one directory, so a repository's sessions
            // are picked out of all of them.
            false => ListFilter::all().with_limit(usize::MAX),
        };
        let listed = services.sessions().list(filter).await?;
        let mut entries = listed.entries;
        entries.retain(|meta| meta.id.as_str() != current);
        if !checkouts.is_empty() {
            entries.retain(|meta| resume::checkout_of(Path::new(&meta.cwd), &checkouts).is_some());
        }
        Ok(Self {
            entries,
            warnings: listed.warnings,
            here: resume::checkout_of(here, &checkouts).cloned(),
            checkouts,
        })
    }

    fn all(&self) -> Vec<&SessionMeta> {
        self.entries.iter().collect()
    }

    /// The checkout other than this one that a session ran in, by its name.
    fn elsewhere(&self, meta: &SessionMeta) -> Option<String> {
        let ran = resume::checkout_of(Path::new(&meta.cwd), &self.checkouts)?;
        let name = ran.file_name()?.to_string_lossy();
        (Some(ran) != self.here.as_ref()).then(|| name.into_owned())
    }

    /// When a session last moved and its model, after the name of its checkout
    /// when that is not this one.
    fn detail(&self, meta: &SessionMeta) -> String {
        let detail = format!("{} · {}", when(&meta.updated_at), meta.model);
        match self.elsewhere(meta) {
            Some(checkout) => format!("{checkout} · {detail}"),
            None => detail,
        }
    }

    /// The id of the row picked out of `sessions`, or `None` when none was.
    async fn pick(
        &self,
        services: &dyn FrontendServices,
        sessions: Vec<&SessionMeta>,
    ) -> Result<Option<String>> {
        // A session the walk had to leave out is named before the list is shown:
        // the one the person is looking for may be the one that could not be read.
        say_warnings(services, &self.warnings);
        if sessions.is_empty() {
            let place = match self.checkouts.is_empty() {
                true => "directory",
                false => "repository",
            };
            services.notice(
                NoticeKind::Feedback,
                &format!("There is no session in this {place} to resume"),
            );
            return Ok(None);
        }
        let items = sessions
            .iter()
            .map(|meta| {
                // The title says which session this is and the id says which one
                // it is to `--resume`; a session that was never titled is still
                // named by what it is rather than by the id twice.
                PickItem::new(pick_label(meta))
                    .with_detail(self.detail(meta))
                    .with_trailing(meta.id.to_string())
            })
            .collect();
        let Some(at) = services.pick("Resume which session?", items).await? else {
            return Ok(None);
        };
        Ok(sessions.get(at).map(|meta| meta.id.to_string()))
    }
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

/// The instant a stamp names, in milliseconds since the epoch, to take one from another.
pub(crate) fn millis_of(stamp: &str) -> Option<i64> {
    let (day, clock) = stamp.strip_suffix('Z')?.split_once('T')?;
    let numbers = |text: &str, between: char| -> Option<[i64; 3]> {
        let parts: Option<Vec<i64>> = text.split(between).map(|part| part.parse().ok()).collect();
        parts?.try_into().ok()
    };
    let [year, month, date] = numbers(day, '-')?;
    let (clock, millis) = clock.split_once('.')?;
    let [hours, minutes, seconds] = numbers(clock, ':')?;
    let seconds = days(year, month, date) * 86_400 + hours * 3_600 + minutes * 60 + seconds;
    Some(seconds * 1_000 + millis.parse::<i64>().ok()?)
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
        "Shows or switches the provider and model this session asks.\n\n\
         - With no argument, the configured default until a turn has run, then the session's own choice\n\
         - With a name, switches; a name that does not resolve changes nothing\n\
         - Only between turns, so interrupt a running turn first"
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
            services.notice(
                NoticeKind::Feedback,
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
                seen::done();
                services.notice(
                    NoticeKind::Feedback,
                    &match model.is_empty() {
                        true => "No model is known for this session".to_owned(),
                        false => format!("Model is currently set to {model}"),
                    },
                );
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
            Ok(info) => {
                seen::done();
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The model is now {}", info.model),
                );
            }
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The model could not be switched to {wanted}: {error}"),
                );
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

    fn aliases(&self) -> Vec<&str> {
        vec!["thinking"]
    }

    fn summary(&self) -> &str {
        "Show or change the reasoning effort this session asks for"
    }

    fn usage(&self) -> &str {
        "[level]"
    }

    fn details(&self) -> &str {
        "Shows or sets the reasoning effort.\n\n\
         - With no argument, the current level and the levels the model supports\n\
         - With a level, switches, and remembers it for this provider and model\n\
         - A level the model does not support, or any level on a model that declares none, changes nothing\n\
         - Only between turns, so interrupt a running turn first"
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
            seen::done();
            services.notice(NoticeKind::Feedback, &reasoning_readout(&info));
            return Ok(());
        }
        if running(&*session).await {
            services.notice(NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then change the reasoning effort",
            );
            return Ok(());
        }
        match session.set_reasoning(Some(level)).await {
            Ok(info) => {
                seen::done();
                services.notice(
                    NoticeKind::Feedback,
                    &match info.effort.as_deref() {
                        Some(effort) => format!("The reasoning effort is now {effort}"),
                        None => "No reasoning effort is set".to_owned(),
                    },
                );
            }
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The reasoning effort could not be set to {level}: {error}"),
                );
            }
        }
        Ok(())
    }
}

/// What `/effort` reports with nothing after it: the effective level and the
/// levels this model supports, or the plain reason there is none to report.
fn reasoning_readout(info: &ReasoningInfo) -> String {
    let mut text = match &info.effort {
        Some(effort) => format!("Reasoning effort is currently set to {effort}"),
        None => "No reasoning effort is set".to_owned(),
    };
    if info.supported.is_empty() {
        text.push_str(". This model declares no reasoning levels");
    } else {
        let levels = info
            .supported
            .iter()
            .map(|level| level.to_string())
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

/// The name `/agents` is routed by. With nothing after it the surface opens its own
/// screen; with anything after it, the command a plugin registered answers.
pub(crate) const AGENTS: &str = "agents";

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
        "Opens every key the terminal answers, where it works, and what it does.\n\n\
         - Type to filter by key, context, or action; `/keybinds <filter>` starts filtered\n\
         - Enter on a row waits for the new key, and asks before taking one another action uses\n\
         - Ctrl+R puts a row back on its own keys\n\
         - A change applies at once and is written to `keybinds.json`; Esc closes"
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
            "/keybinds opens the terminal surface's keybinds screen".to_owned(),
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
        "Prints the release notes built into this version.\n\n\
         - Headed with the running version\n\
         - A build without a changelog or build information says so"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            return Err(Error::Invalid("/changelog takes no arguments".to_owned()));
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
            (Some(version), None) => services.warn(&servo_agent_sdk::Warning::new(
                format!(
                    "No changelog is installed for Servo {version}; this build has no \
                     embedded changelog snapshot."
                ),
                "install a build with its changelog embedded, or read the changelog online",
            )),
            (None, _) => services.warn(&servo_agent_sdk::Warning::new(
                "No changelog is installed: this host did not provide build information.",
                "run /changelog from the servo binary that embeds the build information",
            )),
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
        "Reads config and plugins again and rebuilds the session for the next turn.\n\n\
         - Rebuilds the system prompt, hooks, commands, provider, executor, and context policy\n\
         - Warns only about weaker containment, ignored settings, or a cleared reasoning effort\n\
         - Refused while a turn or plugin command is running\n\
         - A failed reload keeps everything as it was"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            return Err(Error::Invalid(
                "/reload takes no arguments; reloading is never partial".to_owned(),
            ));
        }
        match session.reload().await {
            Ok(report) => {
                if let Some(surfaces) = services.surfaces() {
                    crate::frontend::install_surfaces(services, surfaces.as_ref(), &session);
                }
                seen::done();
                services.notice(
                    NoticeKind::Feedback,
                    "Reloaded config, plugins, and the system prompt",
                );
                // The rest of the report's warnings are about the cache and the
                // plugins, which a reload is expected to touch.
                say_warnings(services, &report.attention);
                Ok(())
            }
            Err(error) => Err(Error::Other(format!(
                "reload failed: {error}; the session kept its previous prompt, plugins, \
                 hooks, commands, provider, executor, and policy"
            ))),
        }
    }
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
        "Lists plugins, or turns one on or off.\n\n\
         - No argument, `ls`, or `list`: every installed plugin, its state, and what it contributes\n\
         - `enable` and `disable` write the user config and report the plugin's contributions\n\
         - Refused for a required plugin, the active frontend, or one providing the selected provider, executor, or context policy\n\
         - A change applies after `/reload`, or in the next session for a frontend"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("ls", "List installed plugins")
                .with_aliases(vec!["list".to_owned()])
                .with_details("With no argument, /plugin does the same."),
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
        let Some(plugins) = services.plugins() else {
            return Err(Error::Invalid(
                "This surface cannot manage plugins".to_owned(),
            ));
        };
        match words.as_slice() {
            [] | ["ls" | "list"] => {
                let rows = plugins.plugins().await?;
                services.print(&plugins_markdown(&rows));
                Ok(())
            }
            ["enable", name] => {
                let toggle = plugins
                    .set_plugin_enabled_for_session(&_session, name, true)
                    .await?;
                services.print(&toggle_markdown(&toggle));
                Ok(())
            }
            ["disable", name] => {
                let toggle = plugins
                    .set_plugin_enabled_for_session(&_session, name, false)
                    .await?;
                services.print(&toggle_markdown(&toggle));
                Ok(())
            }
            _ => Err(Error::Invalid(
                "usage: /plugin, /plugin ls (or list), /plugin enable <name>, or \
                 /plugin disable <name>"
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
        PluginApply::Reload.as_str().to_string()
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
            .map(|hook| format!("{} ({})", hook.point, hook.phase))
            .collect(),
    );
    add(
        "prompts",
        contributions
            .prompts
            .iter()
            .map(|prompt| format!("{} ({})", prompt.id, prompt.order))
            .collect(),
    );
    add("slash", code_list(&contributions.slash_commands));
    add(
        "adornments",
        contributions
            .prompt_adornments
            .iter()
            .map(|adornment| format!("{} ({}, {})", adornment.id, adornment.slot, adornment.order))
            .collect(),
    );
    add(
        "statuses",
        contributions
            .statuses
            .iter()
            .map(|status| format!("{} ({})", status.id, status.priority))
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
    items.iter().map(|item| item.to_string()).collect()
}

/// What `/plugin enable` or `/plugin disable` did.
fn toggle_markdown(toggle: &PluginToggle) -> String {
    let row = &toggle.plugin;
    let state = match (row.enabled, row.required) {
        (true, true) => "enabled (required)",
        (true, false) => "enabled",
        (false, _) => "disabled",
    };
    let mut text = format!("**Plugin {}** {} — {state}\n\n", row.id, row.version);
    let _ = writeln!(
        text,
        "- Contributions: {}",
        contributions_markdown(&row.contributions)
    );
    match (&toggle.config_path, toggle.changed) {
        (Some(path), true) => {
            let _ = writeln!(text, "- Config: wrote {path}");
        }
        (Some(path), false) => {
            let _ = writeln!(text, "- Config: {path} was already up to date");
        }
        (None, _) => text.push_str("- Config: no path was reported\n"),
    }
    let _ = writeln!(text, "- Applies: {}", toggle.apply.as_str());
    if toggle.changed {
        match toggle.apply {
            PluginApply::Reload => {
                text.push_str("\nRun /reload to rebuild the plugin set for this session.");
            }
            PluginApply::NextSession => {
                text.push_str(
                    "\nThis plugin owns a frontend, so the change takes effect in the next \
                     session. Run /reload to rebuild the rest of the plugin set for this \
                     session.",
                );
            }
            _ => {}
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
        "Reads and writes the user config file, never a project `.servo.json`.\n\n\
         - The file is `~/.servo/config.json`, or `$SERVO_CONFIG`\n\
         - No argument, `ls`, or `list`: every key the file sets\n\
         - `get <key>` prints one, and `unset <key>` removes it\n\
         - `set <key> <value...>` takes the rest of the line, as JSON when it parses and as text otherwise\n\
         - A write is validated first and refused without touching the file\n\
         - It says when a change applies, and never applies it to the running session\n\
         - A key is one word: a quoted key segment holding a space is split"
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
        let Some(config) = services.config() else {
            return Err(Error::Invalid(
                "This surface cannot manage configuration".to_owned(),
            ));
        };
        let (verb, rest) = first_word(args);
        let (key, value) = first_word(rest);
        match (verb, key, value) {
            ("" | "ls" | "list", "", "") => {
                let entries = config.config_list().await?;
                services.print(&config_markdown(&entries));
            }
            ("get", key, "") if !key.is_empty() => {
                // A string reads as the text it is; anything else as the JSON
                // `set` would take back.
                let said = match config.config_get(key).await? {
                    Some(serde_json::Value::String(text)) => format!("{key} is set to {text}"),
                    Some(value) => format!("{key} is set to {value}"),
                    None => format!("The user config does not set {key}"),
                };
                seen::done();
                services.notice(NoticeKind::Feedback, &said);
            }
            ("set", key, value) if !value.is_empty() => {
                // For this session, so `<plugin>.disabled` is refused for what
                // the session is using, as `/plugin` refuses it.
                let change = config.config_set_for_session(&session, key, value).await?;
                report_change(services, &change, "Set", "already holds that value");
            }
            ("unset", key, "") if !key.is_empty() => {
                let change = config.config_unset_for_session(&session, key).await?;
                report_change(services, &change, "Removed", "was not set");
            }
            _ => {
                return Err(Error::Invalid(
                    "usage: /config, /config ls, /config get <key>, \
                     /config set <key> <value>, or /config unset <key>"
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

/// A write that changed nothing is a word; one that did is a report.
fn report_change(
    services: &dyn FrontendServices,
    change: &ConfigChange,
    verb: &str,
    unchanged: &str,
) {
    let said = change_markdown(change, verb, unchanged);
    seen::done();
    match change.changed {
        true => services.print(&said),
        false => services.notice(NoticeKind::Feedback, &said),
    }
}

/// What `/config set` or `/config unset` wrote and when it applies, in the
/// words `servo config` uses. A write that changed nothing is one line: there is
/// nothing to apply.
fn change_markdown(change: &ConfigChange, verb: &str, unchanged: &str) -> String {
    if !change.changed {
        return format!("{} {unchanged}", change.key);
    }
    let mut text = format!("**{verb} {}**\n\n", change.key);
    match &change.config_path {
        Some(path) => {
            let _ = writeln!(text, "- Config: wrote {path}");
        }
        None => text.push_str("- Config: no path was reported\n"),
    }
    let _ = writeln!(text, "- Applies: {}", change.apply.as_str());
    match change.apply {
        ConfigApply::Reload => {
            text.push_str("\nRun /reload to pick it up in this session.");
        }
        ConfigApply::NextSession => {
            text.push_str("\nIt applies to the next session (/new or /resume).");
        }
        ConfigApply::Restart => {
            text.push_str("\nRestart servo for it to take effect.");
        }
        _ => {}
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
        "Switches the theme and saves it as `theme` in the user config.\n\n\
         - With a name, switches at once; an unknown name changes nothing\n\
         - With no argument, a list that restyles the screen as you move: Enter saves, Esc restores\n\
         - Themes are the built-in ones and the files in `~/.servo/themes` (or `$SERVO_HOME/themes`)\n\
         - `SERVO_THEME` or `-c theme=` outranks the saved theme at the next start"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let Some(config) = services.config() else {
            return Err(Error::Invalid(
                "This surface cannot change the theme".to_owned(),
            ));
        };
        let list = config.themes().await?;
        match args.trim() {
            "" => choose_theme(services, &*config, &session, &list).await,
            name => {
                services.notice(
                    NoticeKind::Feedback,
                    &match adopt(services, &*config, &session, &list, name).await {
                        Ok(said) | Err(said) => said,
                    },
                );
                Ok(())
            }
        }
    }
}

/// The list `/theme` opens, which shows each theme on the screen as the cursor
/// reaches it and settles on one only when it is taken.
async fn choose_theme(
    services: &dyn FrontendServices,
    config: &dyn ConfigAdmin,
    session: &Arc<dyn SessionHandle>,
    list: &ThemeList,
) -> Result<()> {
    let original = services.theme();
    let mut loaded: Vec<Option<Theme>> = Vec::with_capacity(list.entries.len());
    for entry in &list.entries {
        let theme = if entry.error.is_none() {
            config.theme(&entry.name).await.ok()
        } else {
            None
        };
        loaded.push(theme);
    }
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
        let shown = loaded
            .get(row)
            .and_then(Clone::clone)
            .unwrap_or_else(|| original.clone());
        let _ = services.set_theme(shown);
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
        services.notice(NoticeKind::Feedback, &unusable(&entry.name, error));
        return Ok(());
    }
    match adopt(services, config, session, list, &entry.name).await {
        Ok(said) => services.notice(NoticeKind::Feedback, &said),
        Err(said) => {
            let _ = services.set_theme(original);
            services.notice(NoticeKind::Feedback, &said);
        }
    }
    Ok(())
}

/// Save `name` as the theme and draw in it, giving back what to say: the
/// confirmation, or why nothing changed.
async fn adopt(
    services: &dyn FrontendServices,
    config: &dyn ConfigAdmin,
    session: &Arc<dyn SessionHandle>,
    list: &ThemeList,
    name: &str,
) -> std::result::Result<String, String> {
    let theme = usable(config, list, name).await?;
    // Written as a JSON string, because a name made of digits would otherwise be
    // read as a number.
    let value = serde_json::Value::String(name.to_owned()).to_string();
    config
        .config_set_for_session(session, "theme", &value)
        .await
        .map_err(|error| format!("The theme could not be saved: {error}"))?;
    services
        .set_theme(theme)
        .map_err(|error| format!("The theme could not be applied: {error}"))?;
    seen::done();
    let mut said = format!("The theme is now {name}");
    if let Some(by) = &list.overridden_by {
        let _ = write!(
            said,
            "\n\n{by} outranks the saved theme, so it decides the theme the next time servo starts."
        );
    }
    Ok(said)
}

/// Why a theme that is listed with an error is refused.
fn unusable(name: &str, error: &str) -> String {
    format!("The theme {name} cannot be used: {error}")
}

/// The theme `name` names, or the words for why it cannot be used.
async fn usable(
    config: &dyn ConfigAdmin,
    list: &ThemeList,
    name: &str,
) -> std::result::Result<Theme, String> {
    let Some(entry) = list.entries.iter().find(|entry| entry.name == name) else {
        let names: Vec<String> = list
            .entries
            .iter()
            .map(|entry| entry.name.to_string())
            .collect();
        return Err(format!(
            "No theme is named {name}. The themes are {}",
            names.join(", ")
        ));
    };
    if let Some(error) = &entry.error {
        return Err(unusable(name, error));
    }
    config
        .theme(name)
        .await
        .map_err(|error| format!("The theme {name} could not be loaded: {error}"))
}

/// `/quit`: leave, closing the session the way a finished turn does.
struct Quit;

#[async_trait]
impl SlashCommand for Quit {
    fn name(&self) -> &str {
        "quit"
    }

    fn aliases(&self) -> Vec<&str> {
        vec!["exit", "q"]
    }

    fn summary(&self) -> &str {
        "Leave the surface"
    }

    fn details(&self) -> &str {
        "Closes the session, so resuming it later picks up where you left off. While a turn, \
         an agent, or a background job is still going, it asks first whether to stop them."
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

/// Whether `line` is the command that leaves, under any of its names. One that has
/// arguments is not: `/quit help` asks for its page.
pub(crate) fn leaves(line: &str) -> bool {
    line.trim_end().strip_prefix('/').is_some_and(|name| {
        let name = name.to_lowercase();
        Quit.name() == name || Quit.aliases().contains(&&*name)
    })
}

/// What a session or a listing wanted said before it is shown, as the warnings
/// they are. They are bare text, so printing them as Markdown would show them in
/// the plain voice of a command's output instead of the surface's own.
fn say_warnings(services: &dyn FrontendServices, warnings: &[servo_agent_sdk::Warning]) {
    for warning in warnings {
        services.warn(warning);
    }
}

#[cfg(test)]
pub(crate) mod tests;
