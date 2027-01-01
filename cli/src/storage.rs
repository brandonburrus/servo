//! `servo storage`, `servo session keep`, and the cleanup that a start runs by itself.
//!
//! What can go, and from which sessions, is core's to decide. This reads the settings,
//! asks, and says what happened.

use servo_agent_plugin_sdk::json::sorted;
use std::io::{self, BufRead as _, IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use async_trait::async_trait;
use servo_agent_core::storage::{
    self, Daily as Pass, Gone, Holding, Kinds, Survey, Temporary, Trim, TrimRefusal, Trimmed, Unit,
    Whole,
};
use servo_agent_core::{
    ConfigOverride, LoadedConfig, OverLimit, ProjectConfigPolicy, SessionStore, Sources,
    StorageConfig,
};
pub(crate) use servo_agent_plugin_sdk::readable_size as size;
use servo_agent_plugin_sdk::{
    Error, LOGS_DIR, SessionHandle, SessionId, StorageAdmin, StoragePart, StorageReport,
    StoredSize, TrimReport, TrimRequest, TrimmedSession, USAGE_DIR, grouped, joined,
};

use crate::app::Given;
use crate::args::{Fail, Resume, StorageArgs, StorageTrimArgs};
use crate::deleting::ForSpace;
use crate::out::Out;
use crate::table::{self, printable, printable_json};
use crate::table::{Gives, column};
use crate::verbs::Verb;
use crate::worktree::Worktrees;
use crate::{app, manager, memory, plugins, sessions, style};

/// What the shell offers after `servo storage trim`: the kinds of the default build.
pub(crate) const KINDS: &[&str] = &[
    "checkpoints",
    "snapshots",
    "outputs",
    "jobs",
    "plan",
    "scratch",
];

/// How many of the largest sessions `--json` lists.
const LARGEST: usize = 10;

/// How many sessions a sentence names.
const NAMED: usize = 3;

/// What goes from a session that is deleted.
const WHOLE: &str = "the whole session";

/// Every kind this build knows, those of a plugin that is turned off included: what it
/// left behind still takes space.
pub(crate) fn kinds() -> Result<Kinds, Fail> {
    let manifests: Vec<_> = plugins::builtins()
        .iter()
        .map(|plugin| plugin.manifest())
        .collect();
    Kinds::of(&manifests).map_err(|problem| Fail::new(problem, "fix the plugin's manifest"))
}

/// The store, and what the settings say about it.
struct Context {
    store: SessionStore,
    home: PathBuf,
    kinds: Kinds,
    config: StorageConfig,
    /// Where Servo makes worktrees, when the settings say so in a way that reads.
    worktrees: Option<PathBuf>,
    /// What this command was given, for a session that is deleted.
    given: Given,
}

impl Context {
    fn read(sources: &Sources, given: Given) -> Result<Self, Fail> {
        let loaded = LoadedConfig::read(sources).map_err(app::fail_from)?;
        let store = sessions::store_in(sources)?.0;
        let home = store
            .root()
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        let setup = loaded.sandbox_setup();
        let worktrees = Worktrees::read(&setup.plugins, true, &sources.env, Some(home.clone()))
            .and_then(|worktrees| worktrees.root());
        Ok(Self {
            store,
            home,
            kinds: kinds()?,
            config: loaded.storage(),
            worktrees: worktrees.ok(),
            given,
        })
    }

    /// How a pass deletes whole sessions.
    fn deletes(&self) -> ForSpace<'_> {
        ForSpace {
            store: &self.store,
            overrides: &self.given,
        }
    }

    fn trim(&self, wanted: &Trim) -> Result<Trimmed, TrimRefusal> {
        storage::trim(&self.store, &self.kinds, wanted, &self.deletes())
    }

    /// Refuse `asked` when it has a name that nothing stored goes by.
    fn known(&self, asked: &[String]) -> Result<(), Fail> {
        match unknown(&self.kinds, asked) {
            None => Ok(()),
            Some((name, hint)) => Err(Fail::new(
                format!("{name:?} is nothing that can be trimmed"),
                hint,
            )),
        }
    }
}

/// The first name in `asked` that no kind has, and which names there are.
pub(crate) fn unknown<'a>(kinds: &Kinds, asked: &'a [String]) -> Option<(&'a str, String)> {
    let name = asked.iter().find(|name| !kinds.has(name))?;
    let names: Vec<String> = kinds.names().map(str::to_owned).collect();
    let hint = format!("the kinds are {}", crate::verbs::series(&names, "and"));
    Some((name, hint))
}

/// Where the settings are read from. They are the person's alone, so they are read as
/// from a folder with no project in it, which is then not walked for its config.
fn settings(policy: ProjectConfigPolicy, overrides: &[ConfigOverride]) -> Result<Sources, Fail> {
    app::sources_at(Some(Path::new("/")), policy, &overrides.into())
}

pub(crate) fn run(
    args: StorageArgs,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    let context = Context::read(
        &settings(verb.needs.policy()?, overrides)?,
        overrides.to_vec().into(),
    )?;
    match args {
        StorageArgs::Show { json } => {
            let shown = Shown::read(&context)?;
            for line in each_failed(&shown.survey.unmeasured, "measured") {
                warn(&line);
            }
            let mut out = Out::stdout();
            match json {
                true => out.line(printable_json(sorted(shown.json(&context)).to_string()))?,
                false => out.text(text(&shown.report(&context)))?,
            }
            Ok(0)
        }
        StorageArgs::Trim(args) => {
            let mut on_terminal = |question: &str| {
                let mut out = crate::out::Out::stdout();
                write!(out, "{question}")?;
                out.flush()?;
                let mut answer = String::new();
                io::stdin().lock().read_line(&mut answer)?;
                Ok(answer)
            };
            let ask: Option<Ask<'_>> = match io::stdin().is_terminal() {
                true => Some(&mut on_terminal),
                false => None,
            };
            trim(&context, args, ask)
        }
    }
}

/// `servo session keep <id>`, and with `--off` its opposite.
pub(crate) fn keep(id: &str, kept: bool) -> Result<u8, Fail> {
    let (store, _) = sessions::store()?;
    let id = store.resolve(id).map_err(sessions::fail)?;
    let changed = match storage::keep(&store, &id, kept) {
        Ok(changed) => changed,
        Err(TrimRefusal::Store(error)) => return Err(sessions::fail(error)),
        Err(refusal) => return refuse(&refusal),
    };
    let said = match (kept, changed) {
        (true, true) => format!("Keeping {id}: nothing is removed from it to free disk space."),
        (true, false) => format!("{id} is kept already."),
        (false, true) => format!("No longer keeping {id}."),
        (false, false) => format!("{id} was not kept."),
    };
    Out::stdout().line(style::stdout(said))?;
    Ok(0)
}

/// That `count` sessions are deleted with their conversations.
fn deleting_whole(count: usize) -> String {
    format!(
        "{} deleted with the conversation",
        counted(count, "whole session")
    )
}

pub(crate) fn counted(count: usize, what: &str) -> String {
    match count {
        1 => format!("1 {what}"),
        many => format!("{many} {what}s"),
    }
}

/// What a session is called where it is named in a sentence.
fn named(id: &SessionId, title: Option<&str>) -> String {
    match title {
        Some(title) => format!("\"{}\" ({id})", printable(title)),
        None => id.to_string(),
    }
}

/// What `servo storage` shows.
struct Shown {
    survey: Survey,
    /// The space of what is kept of deleted sessions.
    usage: u64,
    outside: Outside,
}

/// What Servo keeps that the limit does not count. `None` is one that did not read.
struct Outside {
    worktrees: Option<u64>,
    checkouts: usize,
    voice: Option<u64>,
    logs: Option<u64>,
}

impl Outside {
    fn read(context: &Context) -> Self {
        let space = |path: &Path| storage::space(path).ok();
        let worktrees = context.worktrees.as_deref();
        Self {
            worktrees: worktrees.and_then(space),
            checkouts: worktrees.map_or(0, |root| checkouts(root, 3)),
            voice: space(&context.home.join("models").join("voice")),
            logs: space(&context.home.join(LOGS_DIR)),
        }
    }
}

/// How many checkouts there are below `dir`, no deeper than Servo makes them.
fn checkouts(dir: &Path, depth: usize) -> usize {
    if dir.join(".git").exists() {
        return 1;
    }
    let Some(depth) = depth.checked_sub(1) else {
        return 0;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| checkouts(&entry.path(), depth))
        .sum()
}

impl Shown {
    fn read(context: &Context) -> Result<Self, Fail> {
        Ok(Self {
            survey: storage::survey(&context.store, &context.kinds).map_err(sessions::fail)?,
            usage: storage::space(&context.home.join(USAGE_DIR)).unwrap_or(0),
            outside: Outside::read(context),
        })
    }

    /// Each kind, with its space and how many sessions have some, the largest first.
    fn kinds(&self, kinds: &Kinds) -> Vec<(String, u64, usize)> {
        let units = &self.survey.units;
        let mut rows: Vec<_> = kinds
            .names()
            .map(|name| {
                let has = units.iter().map(|unit| unit.sizes.kind(name));
                let bytes = has.clone().sum();
                (name.to_owned(), bytes, has.filter(|had| *had > 0).count())
            })
            .collect();
        rows.sort_by_key(|(_, bytes, _)| std::cmp::Reverse(*bytes));
        rows
    }

    fn conversations(&self) -> u64 {
        let units = self.survey.units.iter();
        units.map(|unit| unit.sizes.conversation).sum()
    }

    fn temporary(&self) -> u64 {
        let units = self.survey.units.iter();
        units.map(|unit| unit.sizes.temporary).sum()
    }

    fn total(&self) -> u64 {
        self.survey.total() + self.usage
    }

    fn other(&self) -> u64 {
        let units = self.survey.units.iter();
        units.map(|unit| unit.sizes.other).sum::<u64>() + self.usage
    }

    fn kept(&self) -> usize {
        self.survey.units.iter().filter(|unit| unit.kept).count()
    }

    /// What there is to show, for the shell and for a frontend.
    fn report(&self, context: &Context) -> StorageReport {
        let mut parts: Vec<_> = self
            .kinds(&context.kinds)
            .into_iter()
            .map(|(name, bytes, sessions)| {
                let note = match sessions {
                    0 => String::new(),
                    count => counted(count, "session"),
                };
                StoragePart::new(name, Some(bytes)).with_note(note)
            })
            .collect();
        let mut stored = counted(self.survey.units.len(), "session");
        if self.kept() > 0 {
            stored.push_str(&format!(", {} kept", self.kept()));
        }
        parts.push(StoragePart::new("conversations", Some(self.conversations())).with_note(stored));
        parts.push(StoragePart::new("temporary", Some(self.temporary())));
        parts.push(StoragePart::new("other", Some(self.other())));
        if self.survey.unreadable > 0 {
            let note = "sessions that cannot be read".to_owned();
            parts
                .push(StoragePart::new("unreadable", Some(self.survey.unreadable)).with_note(note));
        }
        let made = match self.outside.checkouts {
            0 => String::new(),
            count => counted(count, "checkout"),
        };
        let largest = self.largest().into_iter().map(|unit| {
            let kinds = context.config.trim.iter().map(|kind| unit.sizes.kind(kind));
            StoredSize::new(unit.top.id.clone(), unit.sizes.total(), &unit.last_used)
                .with_title(unit.top.title.clone())
                .with_removable(unit.sizes.temporary + kinds.sum::<u64>())
                .with_kept(unit.kept)
        });
        StorageReport::new()
            .with_total(self.total())
            .with_limit(context.config.limit)
            .with_parts(parts)
            .with_outside(vec![
                StoragePart::new("worktrees", self.outside.worktrees).with_note(made),
                StoragePart::new("voice model", self.outside.voice),
                StoragePart::new("logs", self.outside.logs),
            ])
            .with_largest(largest.collect())
            .with_next(self.next(context))
    }

    /// The largest sessions, the largest first.
    fn largest(&self) -> Vec<&Unit> {
        let mut units: Vec<_> = self.survey.units.iter().collect();
        units.sort_by_key(|unit| std::cmp::Reverse(unit.sizes.total()));
        units.truncate(LARGEST);
        units
    }

    /// What the next pass does, in a sentence.
    fn next(&self, context: &Context) -> String {
        let config = &context.config;
        let over = config
            .limit
            .is_some_and(|limit| self.survey.total() > limit);
        if config.over_limit == OverLimit::Warn {
            let over = if over { "Over the limit. " } else { "" };
            return format!(
                "{over}Nothing is removed by itself but temporary files: \
                 session.storage.over_limit is warn."
            );
        }
        let due = self.survey.due(&Trim::by(config));
        let temporary = match due.temporary {
            0 => None,
            bytes => Some(format!("about {} of temporary files", size(bytes))),
        };
        // Whether one of them holds work takes a look at git, which this does not wait for.
        let deleted = match due.deleted {
            0 => String::new(),
            count => format!(
                "\nThen, if they hold no work: {}, about {}",
                deleting_whole(count),
                size(due.deleted_bytes)
            ),
        };
        if due.sessions == 0 {
            if temporary.is_none() && due.deleted > 0 {
                return format!(
                    "Next trim, if they hold no work: {}, about {}",
                    deleting_whole(due.deleted),
                    size(due.deleted_bytes)
                );
            }
            return match (over, temporary) {
                (_, Some(temporary)) => format!("Next trim: {temporary}{deleted}"),
                (true, None) => "Over the limit, and nothing that may be removed is left. \
                         servo session keep --off lets go of a kept session."
                    .to_owned(),
                (false, None) => "Next trim: nothing to remove".to_owned(),
            };
        }
        // Which of the two rules took each is not worth a second number.
        let by_age = config.trim_after_days.filter(|_| !over);
        let age = by_age.map_or_else(String::new, |days| {
            format!(" unused for {}", counted(days as usize, "day"))
        });
        let temporary = temporary.map_or_else(String::new, |files| format!(", and {files}"));
        format!(
            "Next trim: {}{age}, about {}{temporary}{deleted}",
            counted(due.sessions, "session"),
            size(due.bytes)
        )
    }

    fn json(&self, context: &Context) -> serde_json::Value {
        let kinds: Vec<_> = self
            .kinds(&context.kinds)
            .into_iter()
            .map(|(name, bytes, sessions)| {
                serde_json::json!({ "name": name, "bytes": bytes, "sessions": sessions })
            })
            .collect();
        let largest: Vec<_> = self
            .largest()
            .into_iter()
            .map(|unit| {
                serde_json::json!({
                    "id": unit.top.id,
                    "title": unit.top.title,
                    "bytes": unit.sizes.total(),
                    "last_used": unit.last_used,
                    "kept": unit.kept,
                })
            })
            .collect();
        let due = self.survey.due(&Trim::by_itself(&context.config));
        serde_json::json!({
            "schema_version": 1,
            "total_bytes": self.total(),
            "limit_bytes": context.config.limit,
            "sessions": self.survey.units.len(),
            "kept_sessions": self.kept(),
            "kinds": kinds,
            "conversations_bytes": self.conversations(),
            "temporary_bytes": self.temporary(),
            "other_bytes": self.other(),
            "unreadable_bytes": self.survey.unreadable,
            "largest": largest,
            "outside": {
                "worktrees_bytes": self.outside.worktrees,
                "worktrees": self.outside.checkouts,
                "voice_model_bytes": self.outside.voice,
                "logs_bytes": self.outside.logs,
            },
            "next_trim": {
                "sessions": due.sessions,
                "bytes": due.bytes,
                "temporary_bytes": due.temporary,
                "deleted_sessions": due.deleted,
                "deleted_bytes": due.deleted_bytes,
            },
        })
    }
}

/// The report of `servo storage`, as the shell shows it.
fn text(report: &StorageReport) -> String {
    let total = report.total;
    let limit = match report.limit {
        Some(limit) => format!("{} of {}", size(total), size(limit)),
        None => format!("{}, no limit", size(total)),
    };
    let read = |part: &StoragePart| part.bytes.map_or_else(|| "?".to_owned(), size);
    let mut lines = vec![format!("Storage  {limit}"), String::new()];
    lines.extend(report.parts.iter().map(|part| {
        let share = match total {
            0 => 0.0,
            total => part.bytes.unwrap_or(0) as f64 * 100.0 / total as f64,
        };
        let (name, note) = (&part.name, &part.note);
        format!("  {name:<14}{:>9}{share:>6.0}%    {note}", read(part))
    }));
    lines.extend([String::new(), "Outside the limit".to_owned()]);
    lines.extend(report.outside.iter().map(|part| {
        let (name, note) = (&part.name, &part.note);
        format!("  {name:<14}{:>9}           {note}", read(part))
    }));
    lines.extend([String::new(), report.next.clone()]);
    lines
        .iter()
        .map(|line| format!("{}\n", line.trim_end()))
        .collect()
}

/// What `servo doctor` says about storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Health {
    pub(crate) total: u64,
    pub(crate) limit: Option<u64>,
    /// What is left on the disk that holds the sessions, when it says.
    pub(crate) free: Option<u64>,
    /// What the sessions take with everything gone that may be removed.
    pub(crate) least: u64,
    /// A name in `session.storage.trim` that nothing goes by, and which names there are.
    pub(crate) unknown: Option<(String, String)>,
    /// The memory that running sessions use.
    pub(crate) memory: memory::Sessions,
}

/// Look at the storage without changing it.
pub(crate) fn health(sources: &Sources) -> Result<Health, Fail> {
    let context = Context::read(sources, Given::default())?;
    let survey = storage::survey(&context.store, &context.kinds).map_err(sessions::fail)?;
    let everything = Trim {
        after_days: Some(0),
        // Whole sessions go only over a limit.
        limit: Some(0).filter(|_| context.config.over_limit == OverLimit::Delete),
        ..Trim::by(&context.config)
    };
    let total = survey.total();
    let due = survey.due(&everything);
    // Before the first session there is only the folder that Servo's home will be in.
    let free = context
        .home
        .ancestors()
        .find_map(|dir| storage::free_space(dir).ok());
    let unknown = unknown(&context.kinds, &context.config.trim);
    Ok(Health {
        total,
        limit: context.config.limit,
        free,
        least: total.saturating_sub(due.bytes + due.temporary + due.deleted_bytes),
        unknown: unknown.map(|(name, hint)| (name.to_owned(), hint)),
        memory: memory::of_sessions(&context.home),
    })
}

/// Ask the person a yes-or-no question and answer what they typed.
type Ask<'a> = &'a mut dyn FnMut(&str) -> io::Result<String>;

/// The pass a person asks for: `kinds`, or all that goes by itself when they named none,
/// of the session `only` or of those the settings or `older_than` choose.
fn asked(
    context: &Context,
    kinds: Vec<String>,
    older_than: Option<u64>,
    only: Option<SessionId>,
) -> Result<Trim, Fail> {
    let mut wanted = Trim {
        only,
        ..Trim::by(&context.config)
    };
    // Whoever names what to trim has asked for no more than that.
    if !kinds.is_empty() || older_than.is_some() || wanted.only.is_some() {
        wanted.whole = Whole::None;
    }
    if !kinds.is_empty() {
        wanted.kinds = kinds;
        wanted.temporary = Temporary::Leave;
    } else if older_than.is_some() {
        wanted.temporary = Temporary::Chosen;
    }
    context.known(&wanted.kinds)?;
    if let Some(days) = older_than {
        wanted.after_days = Some(days);
        wanted.limit = None;
    }
    Ok(wanted)
}

fn trim(context: &Context, args: StorageTrimArgs, ask: Option<Ask<'_>>) -> Result<u8, Fail> {
    let only = args
        .session
        .map(|id| context.store.resolve(&id).map_err(sessions::fail))
        .transpose()?;
    let mut wanted = asked(context, args.kinds, args.older_than, only)?;
    wanted.dry_run = true;
    let would = match context.trim(&wanted) {
        Ok(would) => would,
        Err(TrimRefusal::Store(error)) => return Err(sessions::fail(error)),
        Err(refusal) => return refuse(&refusal),
    };
    let mut out = Out::stdout();
    if would.is_empty() {
        out.line("Nothing to trim.")?;
        return Ok(failures(&would));
    }
    if args.dry_run || !args.yes {
        out.text(listed(&would))?;
    }
    if args.dry_run {
        out.line(format!("Would {}.", what_goes(&would, "free")))?;
        return Ok(failures(&would));
    }
    if !args.yes {
        let Some(ask) = ask else {
            return Err(Fail::new(
                "storage trim asks before it removes anything, and nobody is there to ask",
                "pass --yes to remove it, or --dry-run to only see it",
            ));
        };
        let goes = what_goes(&would, "Remove");
        let question = format!("{goes}? It cannot be brought back. [y/N] ");
        let answer = ask(&question).map_err(|error| {
            Fail::new(
                format!("the answer could not be read: {error}"),
                "pass --yes to remove it without a question",
            )
        })?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            out.line("Nothing was removed.")?;
            return Ok(1);
        }
    }
    wanted.dry_run = false;
    // Only what the person has seen, whatever has changed since.
    if wanted.whole != Whole::None {
        wanted.whole = Whole::Of(would.deleted.iter().map(|gone| gone.id.clone()).collect());
    }
    let done = match context.trim(&wanted) {
        Ok(done) => done,
        Err(TrimRefusal::Store(error)) => return Err(sessions::fail(error)),
        Err(refusal) => return refuse(&refusal),
    };
    let went = match done.is_empty() {
        true => "Freed nothing".to_owned(),
        false => what_went(&done),
    };
    out.line(format!(
        "{went}. Stored sessions take {}.",
        size(done.total)
    ))?;
    Ok(failures(&done))
}

/// `Remove 2 GiB from 3 sessions, and delete 1 session with its conversation (4 MiB)`, with
/// `trims` as the word for the first half.
fn what_goes(would: &Trimmed, trims: &str) -> String {
    let trimmed = format!(
        "{trims} {} from {}",
        size(would.bytes()),
        counted(would.freed.len(), "session")
    );
    let deleted = format!(
        "{} ({})",
        whole(&would.deleted),
        size(space_of(&would.deleted))
    );
    match (would.freed.is_empty(), would.deleted.is_empty()) {
        (_, true) => trimmed,
        (true, false) => match trims.starts_with(char::is_uppercase) {
            true => format!("Delete {deleted}"),
            false => format!("delete {deleted}"),
        },
        (false, false) => format!("{trimmed}, and delete {deleted}"),
    }
}

/// The same once it is done.
fn what_went(done: &Trimmed) -> String {
    let trimmed = format!(
        "Freed {} from {}",
        size(done.bytes()),
        counted(done.freed.len(), "session")
    );
    let deleted = format!(
        "{} ({})",
        whole(&done.deleted),
        size(space_of(&done.deleted))
    );
    match (done.freed.is_empty(), done.deleted.is_empty()) {
        (_, true) => trimmed,
        (true, false) => format!("Deleted {deleted}"),
        (false, false) => format!("{trimmed}, and deleted {deleted}"),
    }
}

/// `1 session with its conversation`, for sessions that go whole.
fn whole(gone: &[Gone]) -> String {
    match gone.len() {
        1 => "1 session with its conversation".to_owned(),
        many => format!("{many} sessions with their conversations"),
    }
}

fn space_of(gone: &[Gone]) -> u64 {
    gone.iter().map(|gone| gone.bytes).sum()
}

/// Which sessions something goes from, and what.
fn listed(would: &Trimmed) -> String {
    let headers = vec![
        column("FREES", Gives::Nothing),
        column("WHAT", Gives::Wraps),
        column("TITLE", Gives::Title),
        column("ID", Gives::Id),
    ];
    let rows = would.freed.iter().map(|freed| {
        let kinds: Vec<&str> = freed.kinds.keys().map(String::as_str).collect();
        vec![
            size(freed.kinds.values().sum()),
            kinds.join(", "),
            freed.title.clone().unwrap_or_default(),
            freed.id.to_string(),
        ]
    });
    let deleted = would.deleted.iter().map(|gone| {
        vec![
            size(gone.bytes),
            WHOLE.to_owned(),
            gone.title.clone().unwrap_or_default(),
            gone.id.to_string(),
        ]
    });
    table::render(headers, rows.chain(deleted).collect())
}

/// Name the sessions something could not be removed from, and answer the exit code.
fn failures(done: &Trimmed) -> u8 {
    for line in each_failed(&done.failed, "trimmed") {
        warn(&line);
    }
    if let Some(held) = held_back(&done.holding) {
        warn(&held);
    }
    for why in &done.left {
        warn(&still_there(why));
    }
    u8::from(!done.failed.is_empty() || !done.left.is_empty())
}

/// Which sessions could not be `done`, those with the same reason in one line.
fn each_failed<W: std::fmt::Display>(failed: &[(SessionId, W)], done: &str) -> Vec<String> {
    let failed = failed.iter();
    grouped(failed.map(|(id, why)| (id, why.to_string())))
        .into_iter()
        .map(|(ids, why)| {
            let sessions = if ids.len() == 1 {
                "session"
            } else {
                "sessions"
            };
            format!("{sessions} {} could not be {done}: {why}", joined(&ids))
        })
        .collect()
}

/// Which sessions were not deleted since they hold work, the first few by name.
fn held_back(holding: &[Holding]) -> Option<String> {
    let named: Vec<String> = holding
        .iter()
        .take(NAMED)
        .map(|held| {
            let session = named(&held.id, held.title.as_deref());
            format!("{session}: {}", printable(&held.what))
        })
        .collect();
    let more = match holding.len().saturating_sub(named.len()) {
        0 => String::new(),
        more => format!("; and {more} more"),
    };
    (!named.is_empty()).then(|| {
        format!(
            "{} not deleted to save disk space, because work is in {}. {}{more}",
            match holding.len() {
                1 => "1 session was".to_owned(),
                many => format!("{many} sessions were"),
            },
            match holding.len() {
                1 => "it",
                _ => "them",
            },
            named.join("; ")
        )
    })
}

fn still_there(why: &str) -> String {
    format!("something of a deleted session is still there: {why}; the next servo tries again")
}

fn warn(line: &str) {
    // Not `eprintln`, which panics once the terminal is gone.
    let _ = writeln!(
        io::stderr(),
        "{}",
        style::literal(format_args!("warning: {line}"))
    );
}

/// What Servo will not do: the two lines, and exit `1`.
fn refuse(refusal: &TrimRefusal) -> Result<u8, Fail> {
    style::say(style::error(refusal));
    style::say(style::hint(hint(refusal)));
    Ok(1)
}

/// What can be done about a refusal.
pub(crate) fn hint(refusal: &TrimRefusal) -> String {
    match refusal {
        TrimRefusal::Busy => "try again in a moment".to_owned(),
        TrimRefusal::Open(_) => "close it first, everywhere it is open".to_owned(),
        TrimRefusal::Kept(id) => format!("servo session keep {id} --off lets it go"),
        TrimRefusal::Unsettled(id) => {
            format!("servo session resume {id} stops them and says what they were")
        }
        TrimRefusal::Agent { top, .. } => format!("name {top}, which it goes with"),
        TrimRefusal::Store(error) => sessions::hint(error).to_owned(),
    }
}

/// What a frontend asks about storage, under the settings of this command.
pub(crate) struct Admin(Vec<ConfigOverride>);

impl Admin {
    pub(crate) fn new(overrides: Vec<ConfigOverride>) -> Self {
        Self(overrides)
    }

    /// Run `work` where it may read every session, which takes a while.
    async fn beside<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Context) -> servo_agent_plugin_sdk::Result<T> + Send + 'static,
    ) -> servo_agent_plugin_sdk::Result<T> {
        let overrides = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let context = settings(ProjectConfigPolicy::IgnoreUntrusted, &overrides)
                .and_then(|sources| Context::read(&sources, overrides.into()))
                .map_err(failed)?;
            work(&context)
        })
        .await
        .map_err(|error| Error::Other(format!("the storage work did not finish: {error}")))?
    }
}

#[async_trait]
impl StorageAdmin for Admin {
    async fn storage(&self) -> servo_agent_plugin_sdk::Result<StorageReport> {
        self.beside(|context| {
            let report = Shown::read(context).map_err(failed)?.report(context);
            let sessions = memory::of_sessions(&context.home);
            let running = counted(sessions.running, "session");
            Ok(report.with_memory(vec![
                StoragePart::new("this terminal", memory::of_this()),
                StoragePart::new("running sessions", sessions.bytes).with_note(running),
            ]))
        })
        .await
    }

    async fn trim(&self, request: TrimRequest) -> servo_agent_plugin_sdk::Result<TrimReport> {
        self.beside(move |context| {
            let days = request.older_than_days;
            let mut wanted =
                asked(context, request.kinds, days, request.session).map_err(failed)?;
            wanted.dry_run = request.preview;
            if !request.preview && wanted.whole != Whole::None {
                wanted.whole = Whole::Of(request.delete);
            }
            let done = context.trim(&wanted).map_err(refused)?;
            let freed = done.freed.into_iter().map(|freed| {
                TrimmedSession::new(freed.id, freed.title, freed.kinds.into_iter().collect())
            });
            let deleted = done.deleted.into_iter().map(|gone| {
                let what = vec![(WHOLE.to_owned(), gone.bytes)];
                TrimmedSession::new(gone.id, gone.title, what)
            });
            let holding = done.holding.into_iter().map(|held| (held.id, held.what));
            // What is left of a deleted session is taken by the next start, which says so
            // if it cannot.
            Ok(TrimReport::new(done.total)
                .with_freed(freed.collect())
                .with_failed(done.failed)
                .with_deleted(deleted.collect())
                .with_holding(holding.collect()))
        })
        .await
    }

    async fn keep(&self, session: &SessionId, kept: bool) -> servo_agent_plugin_sdk::Result<bool> {
        let id = session.clone();
        self.beside(move |context| storage::keep(&context.store, &id, kept).map_err(refused))
            .await
    }
}

fn failed(fail: Fail) -> Error {
    fail.into_error()
}

/// A refusal is what a person can act on; what the store could not do is a failure.
pub(crate) fn refused(refusal: TrimRefusal) -> Error {
    match refusal {
        TrimRefusal::Store(error) => failed(sessions::fail(error)),
        refusal => Error::Invalid(refusal.to_string()),
    }
}

/// Empty the temporary folder of `session`, which has ended, and of its agents. What cannot
/// be removed now is there for the daily cleanup.
pub(crate) async fn ended(session: &dyn SessionHandle) {
    let (id, dir) = (session.id(), session.dir());
    let Some(store) = dir.as_deref().and_then(Path::parent).map(SessionStore::at) else {
        return;
    };
    let _ = tokio::task::spawn_blocking(move || storage::ended(&store, &id)).await;
}

/// The cleanup that a start runs beside its own work.
///
/// Nothing waits for it. When the command ends first, the next start goes on with it.
pub(crate) struct Daily(JoinHandle<Vec<Said>>);

/// One line about a pass.
#[derive(Debug, PartialEq, Eq)]
enum Said {
    /// What went well, which `--quiet` leaves out.
    Note(String),
    Warning(String),
}

impl Daily {
    /// Begin one, if one is due, under the settings of this command, which goes on in the
    /// session `opens` when there is one.
    pub(crate) fn start(overrides: Vec<ConfigOverride>, opens: Option<Resume>) -> Self {
        Self(std::thread::spawn(move || {
            // A config that does not read is the command's to complain about.
            settings(ProjectConfigPolicy::IgnoreUntrusted, &overrides)
                .and_then(|sources| Context::read(&sources, overrides.into()))
                .map_or_else(|_| Vec::new(), |context| cleaned_up(&context, opens))
        }))
    }

    /// Say what it did, when it is through. The terminal has to be the person's again.
    pub(crate) fn say(self, quiet: bool) {
        if !self.0.is_finished() {
            return;
        }
        for said in self.0.join().unwrap_or_default() {
            match said {
                Said::Note(_) if quiet => {}
                Said::Note(line) => {
                    let line = style::literal(format_args!("servo: {line}"));
                    let _ = writeln!(io::stderr(), "{line}");
                }
                Said::Warning(line) => warn(&line),
            }
        }
    }
}

fn cleaned_up(context: &Context, opens: Option<Resume>) -> Vec<Said> {
    // The one this command is about to open must not go before it does.
    let opens = opens.and_then(|opens| match opens {
        Resume::Id(id) => context.store.resolve(&id).ok(),
        Resume::Latest => {
            let here = manager::workspace(&std::env::current_dir().ok()?).ok()?;
            Some(context.store.latest_in(&here).ok()?.0)
        }
    });
    let deletes = context.deletes();
    match storage::daily(
        &context.store,
        &context.kinds,
        &context.config,
        &deletes,
        opens,
    ) {
        Ok(None) => Vec::new(),
        Ok(Some(pass)) => {
            let unknown = unknown(&context.kinds, &context.config.trim).map(|(name, hint)| {
                Said::Warning(format!(
                    "session.storage.trim lists {name:?}, which is nothing that can be trimmed; \
                     {hint}"
                ))
            });
            let mut said = summarize(&pass, context.config.limit);
            said.extend(unknown);
            said
        }
        Err(error) => vec![Said::Warning(format!(
            "stored sessions could not be cleaned up: {error}"
        ))],
    }
}

/// What there is to say about a pass, which is nothing when it changed nothing and the
/// total is fine.
fn summarize(pass: &Pass, limit: Option<u64>) -> Vec<Said> {
    let mut said = Vec::new();
    if !pass.trimmed.freed.is_empty() {
        said.push(Said::Note(format!(
            "removed {} of old files from {} to save disk space; servo storage shows what is \
             stored",
            size(pass.trimmed.bytes()),
            counted(pass.trimmed.freed.len(), "stored session")
        )));
    }
    let deleted = &pass.trimmed.deleted;
    if !deleted.is_empty() {
        let names = deleted.iter().take(NAMED);
        let names: Vec<_> = names
            .map(|gone| named(&gone.id, gone.title.as_deref()))
            .collect();
        let more = match deleted.len().saturating_sub(names.len()) {
            0 => String::new(),
            more => format!("; and {more} more"),
        };
        said.push(Said::Note(format!(
            "deleted {} to stay under session.storage.limit, {} in all: {}{more}",
            whole(deleted),
            size(space_of(deleted)),
            names.join("; ")
        )));
    }
    said.extend(held_back(&pass.trimmed.holding).map(Said::Warning));
    let left = pass.trimmed.left.iter();
    said.extend(left.map(|why| Said::Warning(still_there(why))));
    let failed = each_failed(&pass.trimmed.failed, "trimmed");
    said.extend(failed.into_iter().map(Said::Warning));
    if let (false, Some(limit)) = (pass.over.is_empty(), limit) {
        let largest: Vec<String> = pass
            .over
            .iter()
            .map(|unit| {
                format!(
                    "{}, {}",
                    named(&unit.top.id, unit.top.title.as_deref()),
                    size(unit.sizes.total())
                )
            })
            .collect();
        said.push(Said::Warning(format!(
            "stored sessions take {}, over the limit of {}. The largest: {}. servo storage trim \
             frees space, and session.storage.limit is the limit",
            size(pass.trimmed.total),
            size(limit),
            largest.join("; ")
        )));
    }
    said
}

#[cfg(test)]
mod tests;
