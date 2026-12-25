//! `servo storage`, `servo session keep`, and the cleanup that a start runs by itself.
//!
//! What can go, and from which sessions, is core's to decide. This reads the settings,
//! asks, and says what happened.

use std::io::{self, BufRead as _, IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use servo_agent_core::storage::{self, Daily as Pass, Kinds, Survey, Trim, TrimRefusal, Trimmed};
use servo_agent_core::{
    ConfigOverride, LoadedConfig, OverLimit, ProjectConfigPolicy, SessionStore, Sources,
    StorageConfig,
};
use servo_agent_sdk::{LOGS_DIR, SessionId};

use crate::args::{Fail, StorageArgs, StorageTrimArgs};
use crate::out::Out;
use crate::table::{self, printable, printable_json};
use crate::verbs::Verb;
use crate::worktree::Worktrees;
use crate::{app, plugins, sessions, style};

/// What the shell offers after `servo storage trim`: the kinds of the default build.
pub(crate) const KINDS: &[&str] = &["checkpoints", "outputs", "jobs"];

/// How many of the largest sessions `--json` lists.
const LARGEST: usize = 10;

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
}

impl Context {
    fn read(sources: &Sources) -> Result<Self, Fail> {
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
        })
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
    let context = Context::read(&settings(verb.needs.policy()?, overrides)?)?;
    match args {
        StorageArgs::Show { json } => {
            let shown = Shown::read(&context)?;
            for (id, why) in &shown.survey.unmeasured {
                warn(&format!("session {id} could not be measured: {why}"));
            }
            let mut out = Out::stdout();
            match json {
                true => out.line(printable_json(shown.json(&context).to_string()))?,
                false => out.text(shown.text(&context))?,
            }
            Ok(0)
        }
        StorageArgs::Trim(args) => {
            let mut on_terminal = |question: &str| {
                let mut out = io::stdout().lock();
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

/// `bytes` as a person reads it: `380 MiB`, `1.8 GiB`.
pub(crate) fn size(bytes: u64) -> String {
    let mut amount = bytes as f64;
    let mut unit = "B";
    for larger in ["KiB", "MiB", "GiB", "TiB"] {
        // What would be shown as 1024 is one of the next.
        if amount < 1023.5 {
            break;
        }
        amount /= 1024.0;
        unit = larger;
    }
    match unit != "B" && amount < 9.95 {
        true => format!("{amount:.1} {unit}"),
        false => format!("{amount:.0} {unit}"),
    }
}

fn counted(count: usize, what: &str) -> String {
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

    fn other(&self) -> u64 {
        let units = self.survey.units.iter();
        units.map(|unit| unit.sizes.other).sum()
    }

    fn kept(&self) -> usize {
        self.survey.units.iter().filter(|unit| unit.kept).count()
    }

    fn text(&self, context: &Context) -> String {
        let total = self.survey.total();
        let limit = match context.config.limit {
            Some(limit) => format!("{} of {}", size(total), size(limit)),
            None => format!("{}, no limit", size(total)),
        };
        let row = |name: &str, bytes: u64, note: String| {
            let share = match total {
                0 => 0.0,
                total => bytes as f64 * 100.0 / total as f64,
            };
            format!("  {name:<14}{:>9}{share:>6.0}%    {note}", size(bytes))
        };
        let mut lines = vec![format!("Storage  {limit}"), String::new()];
        for (name, bytes, sessions) in self.kinds(&context.kinds) {
            let note = match sessions {
                0 => String::new(),
                count => counted(count, "session"),
            };
            lines.push(row(&name, bytes, note));
        }
        let mut stored = counted(self.survey.units.len(), "session");
        if self.kept() > 0 {
            stored.push_str(&format!(", {} kept", self.kept()));
        }
        lines.push(row("conversations", self.conversations(), stored));
        lines.push(row("other", self.other(), String::new()));
        if self.survey.unreadable > 0 {
            let note = "sessions that cannot be read".to_owned();
            lines.push(row("unreadable", self.survey.unreadable, note));
        }

        lines.extend([String::new(), "Outside the limit".to_owned()]);
        let outside = |name: &str, bytes: Option<u64>, note: String| {
            let bytes = bytes.map_or_else(|| "?".to_owned(), size);
            format!("  {name:<14}{bytes:>9}           {note}")
        };
        let made = match self.outside.checkouts {
            0 => String::new(),
            count => counted(count, "checkout"),
        };
        lines.push(outside("worktrees", self.outside.worktrees, made));
        lines.push(outside("voice model", self.outside.voice, String::new()));
        lines.push(outside("logs", self.outside.logs, String::new()));

        lines.extend([String::new(), self.next(context)]);
        lines
            .iter()
            .map(|line| format!("{}\n", line.trim_end()))
            .collect()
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
                "{over}Nothing is removed by itself: session.storage.over_limit is warn."
            );
        }
        let due = self.survey.due(&Trim::by(config));
        if due.sessions == 0 {
            return match over {
                true => "Over the limit, and nothing that may be removed is left. \
                         servo session keep --off lets go of a kept session."
                    .to_owned(),
                false => "Next trim: nothing to remove".to_owned(),
            };
        }
        // Which of the two rules took each is not worth a second number.
        let by_age = config.trim_after_days.filter(|_| !over);
        let age = by_age.map_or_else(String::new, |days| {
            format!(" unused for {}", counted(days as usize, "day"))
        });
        format!(
            "Next trim: {}{age}, about {}",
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
        let mut largest: Vec<_> = self.survey.units.iter().collect();
        largest.sort_by_key(|unit| std::cmp::Reverse(unit.sizes.total()));
        let largest: Vec<_> = largest
            .into_iter()
            .take(LARGEST)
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
        let due = match context.config.over_limit {
            OverLimit::Trim => self.survey.due(&Trim::by(&context.config)),
            OverLimit::Warn => storage::Due::default(),
        };
        serde_json::json!({
            "schema_version": 1,
            "total_bytes": self.survey.total(),
            "limit_bytes": context.config.limit,
            "sessions": self.survey.units.len(),
            "kept_sessions": self.kept(),
            "kinds": kinds,
            "conversations_bytes": self.conversations(),
            "other_bytes": self.other(),
            "unreadable_bytes": self.survey.unreadable,
            "largest": largest,
            "outside": {
                "worktrees_bytes": self.outside.worktrees,
                "worktrees": self.outside.checkouts,
                "voice_model_bytes": self.outside.voice,
                "logs_bytes": self.outside.logs,
            },
            "next_trim": { "sessions": due.sessions, "bytes": due.bytes },
        })
    }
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
}

/// Look at the storage without changing it.
pub(crate) fn health(sources: &Sources) -> Result<Health, Fail> {
    let context = Context::read(sources)?;
    let survey = storage::survey(&context.store, &context.kinds).map_err(sessions::fail)?;
    let everything = Trim {
        after_days: Some(0),
        limit: None,
        ..Trim::by(&context.config)
    };
    let total = survey.total();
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
        least: total.saturating_sub(survey.due(&everything).bytes),
        unknown: unknown.map(|(name, hint)| (name.to_owned(), hint)),
    })
}

/// Ask the person a yes-or-no question and answer what they typed.
type Ask<'a> = &'a mut dyn FnMut(&str) -> io::Result<String>;

fn trim(context: &Context, args: StorageTrimArgs, ask: Option<Ask<'_>>) -> Result<u8, Fail> {
    let kinds = match args.kinds.is_empty() {
        true => context.config.trim.clone(),
        false => args.kinds,
    };
    context.known(&kinds)?;
    let only = args
        .session
        .map(|id| context.store.resolve(&id).map_err(sessions::fail))
        .transpose()?;
    let mut wanted = Trim {
        kinds,
        only,
        dry_run: true,
        ..Trim::by(&context.config)
    };
    if let Some(days) = args.older_than {
        wanted.after_days = Some(days);
        wanted.limit = None;
    }
    let run = |wanted: &Trim| storage::trim(&context.store, &context.kinds, wanted);
    let would = match run(&wanted) {
        Ok(would) => would,
        Err(TrimRefusal::Store(error)) => return Err(sessions::fail(error)),
        Err(refusal) => return refuse(&refusal),
    };
    let mut out = Out::stdout();
    if would.freed.is_empty() {
        out.line("Nothing to trim.")?;
        return Ok(failures(&would));
    }
    if args.dry_run || !args.yes {
        out.text(listed(&would))?;
    }
    let from = counted(would.freed.len(), "session");
    if args.dry_run {
        out.line(format!("Would free {} from {from}.", size(would.bytes())))?;
        return Ok(failures(&would));
    }
    if !args.yes {
        let Some(ask) = ask else {
            return Err(Fail::new(
                "storage trim asks before it removes anything, and nobody is there to ask",
                "pass --yes to remove it, or --dry-run to only see it",
            ));
        };
        let question = format!(
            "Remove {} from {from}? It cannot be brought back. [y/N] ",
            size(would.bytes())
        );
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
    let done = match run(&wanted) {
        Ok(done) => done,
        Err(TrimRefusal::Store(error)) => return Err(sessions::fail(error)),
        Err(refusal) => return refuse(&refusal),
    };
    out.line(format!(
        "Freed {} from {}. Stored sessions take {}.",
        size(done.bytes()),
        counted(done.freed.len(), "session"),
        size(done.total)
    ))?;
    Ok(failures(&done))
}

/// Which sessions something goes from, and what.
fn listed(would: &Trimmed) -> String {
    let headers = ["FREES", "WHAT", "TITLE", "ID"].map(str::to_owned).to_vec();
    let rows = would.freed.iter().map(|freed| {
        let kinds: Vec<&str> = freed.kinds.keys().map(String::as_str).collect();
        vec![
            size(freed.kinds.values().sum()),
            kinds.join(", "),
            freed.title.clone().unwrap_or_default(),
            freed.id.to_string(),
        ]
    });
    table::render(headers, rows.collect())
}

/// Name the sessions something could not be removed from, and answer the exit code.
fn failures(done: &Trimmed) -> u8 {
    for (id, why) in &done.failed {
        warn(&format!("session {id} could not be trimmed: {why}"));
    }
    u8::from(!done.failed.is_empty())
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
    let hint = match refusal {
        TrimRefusal::Busy => "try again in a moment".to_owned(),
        TrimRefusal::Open(_) => "close it first, everywhere it is open".to_owned(),
        TrimRefusal::Kept(id) => format!("servo session keep {id} --off lets it go"),
        TrimRefusal::Unsettled(id) => {
            format!("servo session resume {id} stops them and says what they were")
        }
        TrimRefusal::Agent { top, .. } => format!("name {top}, which it goes with"),
        TrimRefusal::Store(error) => sessions::hint(error).to_owned(),
    };
    eprintln!("{}", style::error(refusal));
    eprintln!("{}", style::hint(hint));
    Ok(1)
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
    /// Begin one, if one is due, under the settings of this command.
    pub(crate) fn start(overrides: Vec<ConfigOverride>) -> Self {
        Self(std::thread::spawn(move || {
            // A config that does not read is the command's to complain about.
            settings(ProjectConfigPolicy::IgnoreUntrusted, &overrides)
                .and_then(|sources| Context::read(&sources))
                .map_or_else(|_| Vec::new(), |context| cleaned_up(&context))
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

fn cleaned_up(context: &Context) -> Vec<Said> {
    match storage::daily(&context.store, &context.kinds, &context.config) {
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
    for (id, why) in &pass.trimmed.failed {
        said.push(Said::Warning(format!(
            "session {id} could not be trimmed: {why}"
        )));
    }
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
