//! The slash commands that act on the terminal surface itself: what it shows, its
//! colours, its keys, and leaving it.
//!
//! The ones that act on the session are the `commands` plugin's, which a process with
//! no terminal links too. Registration is the plugin's job; this is only the list.

use servo_agent_sdk::{NewSession, StoredSession, SwitchTo};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::resume::{self, Named};
use servo_agent_sdk::{
    BuildInfo, CommandDoc, Completion, ConfigAdmin, Error, FrontendServices, ListFilter,
    NoticeKind, PickItem, Result, SessionHandle, SessionId, SessionMeta, SlashCommand,
    SlashCommandEntry, SlashCommandOptions, ThemeList, Warning, WatchFrom,
};

use crate::clipboard::{self, Copied};
use crate::frontend::here;
use crate::keymap::{Key, KeyAction};
use crate::list;
use crate::seen;
use crate::view::MARK;

/// The commands this surface contributes, in the order `/help` lists them.
pub(crate) fn builtins() -> Vec<Arc<SlashCommandEntry>> {
    builtins_with(None)
}

/// The builtins with the host's build facts, which `/changelog` reports.
pub(crate) fn builtins_with(build_info: Option<BuildInfo>) -> Vec<Arc<SlashCommandEntry>> {
    fn own<T: SlashCommand + 'static>(command: T) -> Arc<SlashCommandEntry> {
        Arc::new(SlashCommandEntry::new(
            Arc::new(command),
            SlashCommandOptions::new().for_surface(),
        ))
    }
    vec![
        own(New),
        own(GoTo),
        own(Copy),
        own(Themes),
        own(Diff),
        own(Keybinds),
        own(Changelog::new(build_info)),
        own(Help),
        own(Detach),
        own(Quit),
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
/// daily drivers, security, and configuration and updates, with help and the two that
/// leave at the end. Skills are not listed here: they follow every other command.
const LISTED: [&str; 31] = [
    "new",
    "sessions",
    "fork",
    "rename",
    "copy",
    "model",
    "effort",
    "provider",
    "mcp",
    "worktree",
    "branch",
    "undo",
    "diff",
    "agents",
    "btw",
    "voice",
    "compact",
    "plugin",
    "permissions",
    "sandbox",
    "system-prompt",
    "inspect",
    "storage",
    "theme",
    "keybinds",
    "config",
    "changelog",
    "reload",
    "help",
    "detach",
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
            key: key(KeyAction::CyclePermissions),
            action: "to change the permission mode".to_owned(),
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
            key: format!(
                "{} / {}",
                key(KeyAction::EditFirstQueued),
                key(KeyAction::EditLastQueued)
            ),
            action: "to edit a waiting message".to_owned(),
        },
        Shortcut {
            key: key(KeyAction::ClearQueue),
            action: "to drop waiting messages".to_owned(),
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

/// The order `/help` offers this surface's commands and the `commands` plugin's in: two
/// plugins register them, and a person reads one list.
const OFFERED: [&str; 22] = [
    "new",
    "sessions",
    "fork",
    "rename",
    "copy",
    "diff",
    "model",
    "system-prompt",
    "inspect",
    "effort",
    "plugin",
    "permissions",
    "sandbox",
    "storage",
    "theme",
    "keybinds",
    "config",
    "changelog",
    "reload",
    "help",
    "detach",
    "quit",
];

/// `docs` with the [`OFFERED`] ones in that order, in the places they hold between them,
/// and every other command where it was registered.
fn as_one_list(docs: &[CommandDoc]) -> Vec<&CommandDoc> {
    let place = |doc: &CommandDoc| OFFERED.iter().position(|name| *name == doc.name);
    let mut offered: Vec<&CommandDoc> = docs.iter().filter(|doc| place(doc).is_some()).collect();
    offered.sort_by_key(|doc| place(doc));
    let mut offered = offered.into_iter();
    docs.iter()
        .map(|doc| match place(doc) {
            Some(_) => offered.next().unwrap_or(doc),
            None => doc,
        })
        .collect()
}

/// The commands and subcommands `/help` can explain that start as `typed` does, in the
/// order [`as_one_list`] gives.
fn help_completions(docs: &[CommandDoc], typed: &str) -> Vec<Completion> {
    let typed = typed.trim_start_matches('/').to_lowercase();
    let (path, last) = typed.rsplit_once(' ').unwrap_or(("", &typed));
    let starts = |doc: &CommandDoc| {
        doc.name.starts_with(last) || doc.aliases.iter().any(|alias| alias.starts_with(last))
    };
    let mut level = as_one_list(docs);
    let mut above = String::new();
    for word in path.split_whitespace() {
        let Some(&doc) = level
            .iter()
            .find(|doc| doc.name == word || doc.aliases.iter().any(|alias| alias == word))
        else {
            return Vec::new();
        };
        level = doc.subcommands.iter().collect();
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
        // Asked before the switch, because the session is put away by it. One that
        // committed nothing has no log to come back to, and is not named: a session
        // that only ran commands for the person committed those.
        let watched = session.watch(WatchFrom::Newest(1)).await;
        let previous = watched
            .is_ok_and(|watched| watched.moment.position > 0)
            .then(|| session.id());
        // Where the session works, which a worktree or a resume can move away from
        // where the surface was started.
        let dir = session.cwd().map_or_else(here, Ok)?;
        services
            .switch_to(SwitchTo::New(NewSession::default().with_cwd(dir)))
            .await?;
        // One that goes on without this surface is named with what goes on in it, and that is
        // looked up when it is left.
        let stays = session.activity().surfaces.is_some();
        if let Some(id) = previous.filter(|_| !stays) {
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
        let text = clipboard::reply(&*session, back).await?;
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

/// `/sessions`, also called `/resume`: go to another session. The surface shows its own
/// screen for it with nothing after the name, so this runs for the words after it, and
/// where a host has no list of what runs.
struct GoTo;

/// The words of `/sessions` that act on the session on screen, and what each does.
const KEEP: [(&str, &str); 2] = [
    ("keep", "Keep this session's files from being trimmed"),
    ("keep off", "Stop keeping this session's files"),
];

/// Keep the files of `id` from being trimmed, or stop that.
async fn keep(services: &dyn FrontendServices, id: &SessionId, kept: bool) -> Result<()> {
    let admin = services.storage().ok_or_else(|| {
        Error::Invalid("this surface cannot say what stored sessions take".to_owned())
    })?;
    let changed = match admin.keep(id, kept).await {
        Ok(changed) => changed,
        Err(error) => {
            services.warn(&servo_agent_sdk::Warning::new(
                format!("the session could not be changed: {error}"),
                "check that its folder is writable, then try again",
            ));
            return Ok(());
        }
    };
    services.done();
    let said = match (kept, changed) {
        (true, true) => "Kept: nothing is removed from this session to free disk space",
        (true, false) => "This session is kept already",
        (false, true) => "No longer kept: the cleanup may trim this session once it is old",
        (false, false) => "This session was not kept",
    };
    services.notice(NoticeKind::Feedback, said);
    Ok(())
}

#[async_trait]
impl SlashCommand for GoTo {
    fn name(&self) -> &str {
        SESSIONS[0]
    }

    fn aliases(&self) -> Vec<&str> {
        SESSIONS[1..].to_vec()
    }

    fn summary(&self) -> &str {
        "See what your sessions are doing, and go to one"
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
        let keep = Some(args.trim_start())
            .filter(|typed| !typed.is_empty())
            .and_then(|typed| KEEP.iter().find(|(words, _)| words.starts_with(typed)))
            .map(|(words, does)| Completion::new(*words, *does));
        keep.into_iter()
            .chain(
                resume::offered(&stored.entries, args)
                    .into_iter()
                    .map(|meta| {
                        Completion::new(meta.id.to_string(), stored.detail(meta))
                            .with_label(pick_label(meta))
                    }),
            )
            .collect()
    }

    fn usage(&self) -> &str {
        "[title | id | keep]"
    }

    fn details(&self) -> &str {
        "Lists the running sessions of every project, then the saved ones of this project.\n\n\
         - With words from a title, open the one session they match, or pick among several\n\
         - With an id, or a prefix only one session has, open it directly\n\
         - The session you leave goes on, and keeps what you wrote and did not send\n\
         - A session runs where it ran before, in its own worktree\n\
         - A session another process is writing is reported, not opened"
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("keep", KEEP[0].1)
                .with_usage("[off]")
                .with_details(
                    "The daily cleanup and `/storage trim` leave its files alone. With `off`, \
                     they may trim the session again.",
                ),
        ]
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let line = args.trim();
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["keep"] => return keep(services, &session.id(), true).await,
            ["keep", "off"] => return keep(services, &session.id(), false).await,
            _ => {}
        }
        let stored = Stored::of(services, &here()?, session.id().as_str()).await?;
        let chosen = match line {
            "" => stored.pick(services, stored.all()).await?,
            _ => match resume::named(&stored.entries, line) {
                Named::Id(id) => Some(id.to_owned()),
                Named::Several(matched) => stored.pick(services, matched).await?,
                _ => {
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

/// What a list of sessions says about a fork, after its title: a fork starts
/// with its source's first message, so without this the two rows read the same.
fn lineage(meta: &SessionMeta) -> Option<String> {
    meta.forked_from.as_ref().map(|_| "(forked)".to_owned())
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
pub(crate) fn pick_label(meta: &SessionMeta) -> String {
    let title = meta
        .title
        .clone()
        .unwrap_or_else(|| "Untitled session".to_owned());
    match lineage(meta) {
        Some(mark) => format!("{} {mark}", crate::list::fit(&title, FORK_TITLE)),
        None => title,
    }
}

/// The stored sessions that [`GoTo`] chooses among: those of every checkout of the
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
                &format!("There is no session in this {place} to open"),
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
        let Some(at) = services.pick("Open which session?", items).await? else {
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
pub(crate) fn when(stamp: &str) -> String {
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

/// The name `/sessions` is routed by, and the second one it has. With nothing after it the
/// surface opens its own screen; with words after it, the command opens the session that
/// they name.
pub(crate) const SESSIONS: [&str; 2] = ["sessions", "resume"];

/// The name `/agents` is routed by. With nothing after it the surface opens its own
/// screen; with anything after it, the command a plugin registered answers.
pub(crate) const AGENTS: &str = "agents";

/// The name `/diff` is routed by: the surface opens its own screen for it.
pub(crate) const DIFF: &str = "diff";

/// `/diff`: what changed in the files.
struct Diff;

#[async_trait]
impl SlashCommand for Diff {
    fn name(&self) -> &str {
        DIFF
    }

    fn usage(&self) -> &str {
        "[view]"
    }

    fn summary(&self) -> &str {
        "Show the files that changed, and how"
    }

    fn details(&self) -> &str {
        "Opens the files that changed, on the last turn unless a view is named. Nothing in \
         it changes a file.\n\n\
         - `/diff` shows what changed while the last turn ran, whoever changed it\n\
         - `/diff uncommitted` shows what changed since the last commit\n\
         - `/diff session` shows what changed since before the session's first turn\n\
         - `/diff branch` shows what changed since this branch left the default one\n\
         - Tab goes to the next view, Enter opens a file, and Esc goes back\n\
         - Ctrl+R shows the files as they are now, when they changed since\n\
         - An agent that works in its own copy of the project has a row of its own"
    }

    async fn completions(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        [
            ("uncommitted", "Since the last commit"),
            ("session", "Since before the session's first turn"),
            ("branch", "Since this branch left the default one"),
        ]
        .into_iter()
        .map(|(value, detail)| Completion::new(value, detail))
        .collect()
    }

    async fn run(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // The terminal opens the views there are itself, so what gets here names none.
        // Another surface has no such screen.
        Err(Error::Invalid(match args.trim() {
            "" | "uncommitted" | "session" | "branch" => {
                "/diff opens the terminal surface's diff screen".to_owned()
            }
            other => format!(
                "/diff has no view called {other}: use uncommitted, session or branch, or \
                 nothing for the last turn"
            ),
        }))
    }
}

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

/// The name of `/detach`, which the terminal surface runs itself: only the surface can leave,
/// and only it knows whether the session goes on then.
pub(crate) const DETACH: &str = "detach";

/// `/detach`: leave, and let the session go on.
struct Detach;

#[async_trait]
impl SlashCommand for Detach {
    fn name(&self) -> &str {
        DETACH
    }

    fn summary(&self) -> &str {
        "Leave the session running"
    }

    fn details(&self) -> &str {
        "Leaves at once, also while a turn, an agent, or a background job is still going, and \
         says how to come back."
    }

    async fn run(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // The terminal runs this command itself, so it never gets here.
        Err(Error::Invalid(
            "/detach leaves the terminal surface".to_owned(),
        ))
    }
}

/// Whether `line` is `/detach`. One that has arguments is not: `/detach help` asks for its
/// page.
pub(crate) fn detaches(line: &str) -> bool {
    let name = line.trim_end().strip_prefix('/');
    name.is_some_and(|name| name.eq_ignore_ascii_case(DETACH))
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
pub(crate) mod testing;

#[cfg(test)]
pub(crate) mod tests;
