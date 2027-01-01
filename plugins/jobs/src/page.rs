//! What `/jobs` shows: the background commands, with the end of each one's log beside
//! them. It stays up, and says what they do as they do it.
//!
//! Agents are not among them. They have a conversation and not a log, and `/agents` has
//! them all.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    OpenPage, Page, PageAct, PageAction, PageAnswer, PageChoice, PageKey, PagePart, PageQuestion,
    Result, Role, Sheet, WakeTimer,
};
use tokio::time::{Interval, MissedTickBehavior};

use crate::manager::{self, Host, JobStatus, Listed, Record, now_ms};
use crate::render::{cell, format_age};
use crate::timer;

/// The lines of a log that stand beside the list.
const LAST_LINES: usize = 6;

/// The lines of an open log. A log can be 50 MB, and all of what is open is laid out and
/// sent to a surface in another process.
pub(crate) const OPEN_LINES: usize = 2_000;

/// The most of an open log that is read, so that one with hardly a newline in it is not
/// all read, laid out and sent. A job that prints lines is well within it.
pub(crate) const OPEN_BYTES: u64 = 1024 * 1024;

/// The most of a log that is read for the lines beside the list.
const LAST_BYTES: u64 = 16 * 1024;

/// How often the jobs are looked at while the page is up. Nothing says that a job printed
/// something, so its log is asked.
const REFRESH: Duration = Duration::from_secs(1);

const STOP: &str = "stop";

/// What replaces the secrets in a text.
pub(crate) type Redact = dyn Fn(&str) -> String + Send + Sync;

/// How a job stands: the sign in front of it, and the words.
struct Standing {
    mark: BrowserCell,
    says: String,
    tone: Role,
}

impl Standing {
    fn new(mark: &str, says: impl Into<String>, tone: Role) -> Self {
        Self {
            mark: BrowserCell::new(mark, tone),
            says: says.into(),
            tone,
        }
    }

    fn of(record: &Record) -> Self {
        if record.unverified.is_some() {
            return Self::new("▲", "Unknown", Role::Warn);
        }
        match (record.status, record.exit_code, record.signal) {
            (JobStatus::Running, ..) => Self::new("●", "Running", Role::User),
            (JobStatus::Killed, ..) => Self::new("–", "Stopped", Role::Faint),
            (JobStatus::Exited, Some(0), _) => Self::new("✓", "Finished", Role::User),
            (JobStatus::Exited, Some(code), _) => {
                Self::new("✗", format!("Failed with exit code {code}"), Role::Alert)
            }
            (JobStatus::Exited, None, Some(signal)) => {
                Self::new("✗", format!("Ended by signal {signal}"), Role::Alert)
            }
            (JobStatus::Exited, None, None) => Self::new("✗", "Failed", Role::Alert),
        }
    }
}

/// Whether a job belongs under `Running`. One that could not be checked may still be.
pub(crate) fn is_running(job: &Listed) -> bool {
    job.record.status.is_running() || job.record.unverified.is_some()
}

/// The jobs in the order they are listed: the ones that run first, and the newest first
/// among each.
pub(crate) fn in_order(mut jobs: Vec<Listed>) -> Vec<Listed> {
    // They come sorted by id, which counts up.
    jobs.reverse();
    jobs.sort_by_key(|job| !is_running(job));
    jobs
}

/// The words of a job's command line.
pub(crate) fn command(record: &Record, redact: &Redact) -> String {
    cell(&record.argv.join(" "), redact)
}

/// What a job is called: its name, or its command when it was given none.
pub(crate) fn name(record: &Record, redact: &Redact) -> String {
    record
        .name
        .as_deref()
        .map(|name| cell(name, redact))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| command(record, redact))
}

fn ago(at_ms: u64, now: u64) -> String {
    format_age(now.saturating_sub(at_ms) / 1000)
}

/// The row of one job.
pub(crate) fn row(job: &Listed, now: u64, redact: &Redact) -> BrowserRow {
    BrowserRow::new(
        name(&job.record, redact),
        Standing::of(&job.record).mark,
        vec![0],
    )
    .with_cells(vec![BrowserCell::new(
        ago(job.record.started_at_ms, now),
        Role::Dim,
    )])
}

/// What stands beside the list for one job.
pub(crate) fn details(job: &Listed, now: u64, redact: &Redact) -> Vec<PagePart> {
    let record = &job.record;
    let standing = Standing::of(record);
    let mut parts = vec![
        PagePart::Command {
            text: command(record, redact),
        },
        PagePart::text(""),
        PagePart::Field {
            name: "State".to_owned(),
            value: standing.says,
            tone: standing.tone,
        },
    ];
    if let Some(why) = &record.unverified {
        parts.push(PagePart::field("Why", cell(why, redact)));
    }
    parts.push(PagePart::field(
        "Started",
        format!("{} ago", ago(record.started_at_ms, now)),
    ));
    if let Some(ended) = record.ended_at_ms.filter(|_| !is_running(job)) {
        parts.push(PagePart::field("Ended", format!("{} ago", ago(ended, now))));
    }
    parts.push(PagePart::heading("Last lines"));
    parts.push(match tail(job, LAST_LINES, LAST_BYTES, redact) {
        Ok((text, _)) if text.is_empty() => PagePart::note(nothing(job)),
        Ok((text, _)) => PagePart::Output { text },
        Err(why) => PagePart::note(why),
    });
    parts
}

/// The log of one job, which has the whole page.
pub(crate) fn log(job: &Listed, redact: &Redact) -> Vec<PagePart> {
    let standing = Standing::of(&job.record);
    let mut parts = vec![
        PagePart::Command {
            text: command(&job.record, redact),
        },
        PagePart::text(""),
        // Where the details are not beside the list, this is the one place that says it.
        PagePart::Field {
            name: "State".to_owned(),
            value: standing.says,
            tone: standing.tone,
        },
        PagePart::text(""),
    ];
    let (text, more) = match tail(job, OPEN_LINES + 1, OPEN_BYTES, redact) {
        Ok(read) => read,
        Err(why) => {
            parts.push(PagePart::note(why));
            return parts;
        }
    };
    if text.is_empty() {
        parts.push(PagePart::note(nothing(job)));
        return parts;
    }
    let over = text.lines().count() > OPEN_LINES;
    let text = match text.split_once('\n') {
        Some((_, rest)) if over => {
            parts.push(PagePart::note(format!(
                "These are the last {OPEN_LINES} lines. /jobs logs {} --from 0 prints all of it.",
                job.record.id
            )));
            rest.to_owned()
        }
        _ => {
            // There is more before this, and it is not lines that stopped it.
            if more {
                parts.push(PagePart::note(format!(
                    "This is only the end of the log. /jobs logs {} --from 0 prints all of it.",
                    job.record.id
                )));
            }
            text
        }
    };
    parts.push(PagePart::text(text));
    if job.record.truncated {
        parts.push(PagePart::note(
            "The log reached its size limit, so later output was not kept.",
        ));
    }
    parts
}

fn nothing(job: &Listed) -> &'static str {
    match is_running(job) {
        true => "It has not printed anything yet.",
        false => "It printed nothing.",
    }
}

/// The last lines of a job's log, but no more than `bytes` of it, and whether it has more
/// before that. Or why it cannot be read.
fn tail(job: &Listed, lines: usize, bytes: u64, redact: &Redact) -> Result<(String, bool), String> {
    let path = job.log.as_deref().unwrap_or(Path::new(""));
    manager::read_end(path, lines, bytes, redact)
        .map(|(text, more)| (text.trim_end_matches('\n').to_owned(), more))
        .map_err(|error| cell(&format!("The log could not be read: {error}"), redact))
}

/// Whether a job says `text`, which is in lower case, in its name, its command, or the part
/// of its log that opens.
pub(crate) fn says(job: &Listed, text: &str, redact: &Redact) -> bool {
    let has = |said: &str| said.to_lowercase().contains(text);
    has(&name(&job.record, redact))
        || has(&command(&job.record, redact))
        || tail(job, OPEN_LINES, OPEN_BYTES, redact).is_ok_and(|(log, _)| has(&log))
}

/// The jobs as the page has them.
#[derive(Clone)]
pub(crate) struct Jobs {
    listed: Vec<Listed>,
    timer: Option<WakeTimer>,
    now: u64,
    redact: Arc<Redact>,
    rows: Vec<BrowserRow>,
    /// The job of each row. A heading has none, and neither has the timed wake.
    of: Vec<Option<usize>>,
}

impl Jobs {
    pub(crate) async fn read(host: &Host, redact: Arc<Redact>) -> Result<Self> {
        let timer = host.background().and_then(|background| background.timer());
        Ok(Self::new(
            manager::list(host).await?,
            timer,
            now_ms(),
            redact,
        ))
    }

    fn new(listed: Vec<Listed>, timer: Option<WakeTimer>, now: u64, redact: Arc<Redact>) -> Self {
        let listed = in_order(listed);
        let mut rows = Vec::new();
        let mut of = Vec::new();
        for (runs, title) in [(true, "Running"), (false, "Ended")] {
            let jobs = listed.iter().enumerate();
            let mut jobs = jobs.filter(|(_, job)| is_running(job) == runs).peekable();
            let timer = timer.filter(|_| runs);
            if jobs.peek().is_none() && timer.is_none() {
                continue;
            }
            let label = rows.len();
            rows.push(
                BrowserRow::new(title, BrowserCell::default(), vec![0])
                    .with_kind(BrowserRowKind::Label),
            );
            of.push(None);
            let stop = PageAction::new(STOP, Some(PageKey::Letter('x')), "Stop");
            if let Some(timer) = timer {
                rows.push(
                    timer::row(&timer, now)
                        .with_under(Some(label))
                        .with_sheets(vec![Sheet::Details])
                        .with_actions(vec![stop.clone()]),
                );
                of.push(None);
            }
            for (at, job) in jobs {
                let stop = stop.clone();
                rows.push(
                    row(job, now, &*redact)
                        .with_id(job.record.id.clone())
                        .with_under(Some(label))
                        .with_sheets(vec![Sheet::Details, Sheet::Whole])
                        .with_actions(if runs { vec![stop] } else { Vec::new() })
                        .with_follow(runs),
                );
                of.push(Some(at));
            }
        }
        Self {
            listed,
            timer,
            now,
            redact,
            rows,
            of,
        }
    }

    pub(crate) fn page(&self) -> Page {
        let view = BrowserView::new("", vec![0]);
        let browser = Browser::new(
            vec![view],
            vec![BrowserColumn::new("Age")],
            self.rows.clone(),
        );
        let empty = vec![
            PagePart::text("No jobs yet."),
            PagePart::text(""),
            PagePart::note(
                "The model starts one when a command should keep running, such as a dev server.",
            ),
        ];
        Page::browser("Jobs", browser.with_empty(empty), self.clone())
    }

    fn job(&self, row: usize) -> Option<&Listed> {
        self.listed.get((*self.of.get(row)?)?)
    }

    fn is_timer(&self, row: usize) -> bool {
        let row = self.rows.get(row);
        row.is_some_and(|row| row.id == timer::ID)
    }

    /// Whether the page would say something else of `other`.
    fn differs(&self, other: &Self) -> bool {
        // An age that is said differently is the only thing the clock changes.
        let ended = |jobs: &Self| -> Vec<Option<String>> {
            let ends = jobs.listed.iter().map(|job| job.record.ended_at_ms);
            ends.map(|end| end.map(|at| ago(at, jobs.now))).collect()
        };
        self.rows != other.rows || self.listed != other.listed || ended(self) != ended(other)
    }
}

impl BrowserSource for Jobs {
    fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart> {
        match (self.job(row), sheet) {
            (None, _) => match self.timer.filter(|_| self.is_timer(row)) {
                Some(timer) => timer::details(&timer, self.now),
                None => Vec::new(),
            },
            (Some(job), Sheet::Whole) => log(job, &*self.redact),
            (Some(job), _) => details(job, self.now, &*self.redact),
        }
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |row: &usize| {
            let job = self.job(*row);
            job.is_some_and(|job| says(job, &text, &*self.redact))
                || (self.is_timer(*row) && timer::NAME.to_lowercase().contains(&text))
        };
        (0..self.rows.len()).filter(says).collect()
    }
}

/// The page while it is up.
struct Up<'a> {
    page: Box<dyn OpenPage>,
    host: &'a Host,
    jobs: Jobs,
    tick: Interval,
}

/// Do what the person asks for on `page`, which shows `jobs`, until they close it.
pub(crate) async fn attend(page: Box<dyn OpenPage>, host: &Host, jobs: Jobs) {
    let mut tick = tokio::time::interval(REFRESH);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // The first one comes at once, and the page is as new as that.
    tick.reset();
    let mut up = Up {
        page,
        host,
        jobs,
        tick,
    };
    loop {
        let act = tokio::select! {
            act = up.page.next() => act,
            _ = up.tick.tick() => {
                up.refresh().await;
                continue;
            }
        };
        match act {
            Some(act) if act.action == STOP => up.stop(&act).await,
            Some(_) => {}
            None => return,
        }
    }
}

impl Up<'_> {
    /// Show the jobs as they are now. What is up stays when they cannot be read.
    async fn refresh(&mut self) {
        let Ok(jobs) = Jobs::read(self.host, Arc::clone(&self.jobs.redact)).await else {
            return;
        };
        if self.jobs.differs(&jobs) {
            self.page.show(jobs.page());
            self.jobs = jobs;
        }
    }

    /// Nothing is lost with it that could not be asked for again, so it goes at once.
    async fn stop_timer(&mut self) {
        let background = self.host.background();
        let stopped = background.is_some_and(|background| background.stop_timer());
        self.refresh().await;
        self.page.say(match stopped {
            true => "Stopped the timed wake",
            false => "The timed wake has fired already",
        });
    }

    async fn stop(&mut self, act: &PageAct) {
        let id = act.row().unwrap_or_default().to_owned();
        if id == timer::ID {
            return self.stop_timer().await;
        }
        let Some(job) = self.jobs.listed.iter().find(|job| job.record.id == id) else {
            return;
        };
        let redact = Arc::clone(&self.jobs.redact);
        let name = name(&job.record, &*redact);
        let mut text = vec![PagePart::note(command(&job.record, &*redact))];
        if job.record.name.is_none() {
            // The title has said it.
            text.clear();
        }
        let question = PageQuestion::new(format!("Stop {name}?"))
            .with_text(text)
            .with_choices(vec![
                PageChoice::new("Keep it running"),
                PageChoice::new("Stop"),
            ]);
        if self.page.ask(question).await != Some(PageAnswer::Chosen(1)) {
            return;
        }
        self.page.say(&format!("Stopping {name}"));
        let stopped = manager::kill(self.host, &id, None).await;
        self.refresh().await;
        self.page.say(&match stopped {
            Ok(record) if record.status == JobStatus::Killed => format!("Stopped {name}"),
            Ok(_) => format!("{name} ended by itself"),
            Err(error) => redact(error.message()),
        });
    }
}

#[cfg(test)]
mod tests;
