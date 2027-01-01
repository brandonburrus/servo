//! `/automation`: the automations in a list, and all that the owner does with one.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use jiff::ZonedDateTime;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserSource, BrowserView, CommandActivity,
    FrontendServices, NoticeKind, OpenPage, Page, PageAction, PageAnswer, PageChoice, PagePart,
    PageQuestion, QuestionLine, Result, Role, RunItem, RunOutlook, SessionHandle, Sheet,
    SlashCommand, StoredSession, SwitchTo, shown_path,
};
use tokio::time::{Instant, MissedTickBehavior};

use crate::check::Check;
use crate::check::script::language;
use crate::desk::Standing;
use crate::file::Automation;
use crate::limits::dollars;
use crate::listing::{Form, plain_table, spelled_limits};
use crate::log::Outcome;
use crate::manage::{Automations, Listed, NotStarted, last, next};
use crate::schedule::Schedule;
use crate::state::{Day, Fix};
use crate::trial::short;
use crate::words::{
    clock, commands, field, goes_to, own, past, starting, steps, times, trusts, uncolored,
};

const SUMMARY: &str = "Show the tasks that start by themselves, and turn one on or off.";
const DETAILS: &str = "Lists your automations: when each runs next, how its last run ended, and \
     what it cost today. Open one to see its task, its settings, and its last runs, and open a run \
     to go to its session. `Ctrl+K` runs one now, turns it on or off, or deletes it.\n\n\
     To make one, ask for it in the conversation. You see the whole of it before it is turned on.";

/// How often the page shows what is kept of them while it is up, and how often it looks at the
/// runs themselves, which reads all that they did.
const REFRESH: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_secs(10);

/// How many runs of one are listed.
const RUNS: usize = 10;

const RUN: &str = "run";
const ON: &str = "on";
const OFF: &str = "off";
const DELETE: &str = "delete";
const OPEN: &str = "open";

pub(crate) struct AutomationSlash {
    automations: Automations,
}

impl AutomationSlash {
    pub(crate) fn new(automations: Automations) -> Self {
        Self { automations }
    }
}

#[async_trait]
impl SlashCommand for AutomationSlash {
    fn name(&self) -> &str {
        "automation"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening automations")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        DETAILS
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            services.notice(
                NoticeKind::Feedback,
                "/automation takes nothing after it; servo automation has a command for each",
            );
            return Ok(());
        }
        let redact: Arc<Redact> = Arc::new(move |text: &str| session.redact_text(text));
        let shown = Shown::read(&self.automations, HashMap::new(), redact, true).await;
        let shown = match shown {
            Ok(shown) => shown,
            Err(why) => {
                services.notice(NoticeKind::Feedback, &why);
                return Ok(());
            }
        };
        let Ok(page) = services.open_page(shown.page()).await else {
            // A surface without pages has them as text.
            match self
                .automations
                .ls(&ZonedDateTime::now(), Form::Text(&uncolored, plain_table))
                .await
            {
                Ok(text) => services.print(&format!("```\n{text}```")),
                Err(why) => services.notice(NoticeKind::Feedback, &why),
            }
            return Ok(());
        };
        let up = Up {
            automations: &self.automations,
            page,
            shown,
            settled: Instant::now(),
        };
        let Some(run) = up.attend().await else {
            return Ok(());
        };
        let to = SwitchTo::Stored(StoredSession::new(run));
        match services.switch_to(to).await {
            Ok(_) => {}
            Err(error) => services.notice(NoticeKind::Feedback, error.message()),
        }
        Ok(())
    }
}

/// What replaces the secrets in a text.
type Redact = dyn Fn(&str) -> String + Send + Sync;

/// What a run of each would be, for the version of its file that it was asked for. It takes
/// a while to know, so it is asked once.
type Outlooks = HashMap<String, (Automation, Option<RunOutlook>)>;

/// The automations as the page has them.
#[derive(Clone)]
struct Shown {
    all: Vec<Listed>,
    today: Day,
    most: u64,
    now: ZonedDateTime,
    home: Option<std::path::PathBuf>,
    outlooks: Outlooks,
    redact: Arc<Redact>,
}

impl Shown {
    async fn read(
        automations: &Automations,
        outlooks: Outlooks,
        redact: Arc<Redact>,
        settles: bool,
    ) -> std::result::Result<Self, String> {
        let now = ZonedDateTime::now();
        let (all, today) = match settles {
            true => automations.all(&now).await?,
            false => automations.kept(&now)?,
        };
        Ok(Self {
            all,
            today,
            most: automations.desk.day_cost_micros,
            now,
            home: automations.desk.host.user_home(),
            outlooks,
            redact,
        })
    }

    /// One of which it is not known yet what a run would be.
    fn unknown(&self) -> Option<&Automation> {
        let mut read = self
            .all
            .iter()
            .filter_map(|listed| listed.standing.automation());
        read.find(|automation| {
            let known = self.outlooks.get(&automation.name);
            known.is_none_or(|(asked, _)| asked != *automation)
        })
    }

    /// Whether the page would say something else of `other`.
    fn differs(&self, other: &Self) -> bool {
        self.all != other.all
            || self.today != other.today
            || self.outlooks != other.outlooks
            || self.now.date() != other.now.date()
    }

    fn page(&self) -> Page {
        let view = BrowserView::new("", vec![0, 1, 2]).with_table(Some("Name".to_owned()));
        let columns = vec![
            BrowserColumn::new("Next"),
            BrowserColumn::new("Last run").with_optional(true),
            BrowserColumn::new("Today"),
        ];
        let rows = self.all.iter().map(|listed| self.row(listed)).collect();
        let empty = vec![
            PagePart::text("You have no automations yet."),
            PagePart::text(""),
            PagePart::note(
                "Ask for one in the conversation, such as \"every weekday at 9, tell me which new \
                 issues need me\". You see the whole of it before it is turned on.",
            ),
            PagePart::text(""),
            PagePart::note("Or write one yourself: servo automation add <name>"),
        ];
        let facts = match self.all.is_empty() {
            true => Vec::new(),
            false => {
                let spent = dollars(self.today.spent.cost_micros);
                let said = format!("Today {spent} of {}", dollars(self.most));
                vec![BrowserCell::new(said, Role::Dim)]
            }
        };
        let browser = Browser::new(vec![view], columns, rows)
            .with_empty(empty)
            .with_facts(facts);
        Page::browser("Automations", browser, self.clone())
    }

    fn row(&self, listed: &Listed) -> BrowserRow {
        let waits = listed.entry.runs.iter().any(|run| run.needs_you);
        let (mark, tone, state) = match &listed.standing {
            _ if waits => ("?", Role::Warn, "A run waits for you"),
            Standing::On(_) if listed.trouble().is_some() => ("!", Role::Warn, "On"),
            Standing::On(_) => ("●", Role::User, "On"),
            Standing::Off(..) => ("○", Role::Faint, "Off"),
            Standing::Changed(..) => ("!", Role::Warn, "Off, changed"),
            Standing::Broken(_) => ("!", Role::Warn, "Off, cannot be read"),
        };
        let next = match waits {
            true => state.to_owned(),
            false => next(listed, &self.now),
        };
        let next_tone = match tone {
            Role::User => Role::Prose,
            other => other,
        };
        let last = last(listed, &self.now).unwrap_or_else(|| "Never".to_owned());
        let today = dollars(listed.entry.day.spent.cost_micros);
        let turns = match &listed.standing {
            Standing::On(_) if !listed.drafted => vec![(OFF, "Turn it off")],
            Standing::On(_) => vec![
                (ON, "Look at the change and turn it on"),
                (OFF, "Turn it off"),
            ],
            Standing::Changed(..) => vec![(ON, "Look at the change and turn it on")],
            Standing::Off(..) => vec![(ON, "Turn it on")],
            Standing::Broken(_) => Vec::new(),
        };
        let runs = matches!(&listed.standing, Standing::On(_))
            || matches!(&listed.standing, Standing::Off(..)) && listed.entry.approved.is_some();
        let mut actions = Vec::new();
        if runs {
            actions.push(PageAction::new(RUN, None, "Run it now"));
        }
        actions.extend(
            turns
                .iter()
                .map(|(id, label)| PageAction::new(*id, None, *label)),
        );
        actions.push(PageAction::new(DELETE, None, "Delete it"));
        let title = listed.standing.automation();
        let title = title.map(|automation| self.redacted(&automation.description));
        BrowserRow::new(&listed.name, BrowserCell::new(mark, tone), vec![0])
            .with_id(listed.name.clone())
            .with_title(title)
            .with_at(state.to_owned())
            .with_cells(vec![
                BrowserCell::new(self.redacted(&next), next_tone),
                BrowserCell::new(last, Role::Dim),
                BrowserCell::new(today, Role::Prose),
            ])
            .with_actions(actions)
    }

    fn redacted(&self, text: &str) -> String {
        (self.redact)(text)
    }

    fn details(&self, listed: &Listed) -> Vec<PagePart> {
        let mut parts = Vec::new();
        let warn = |value: String| PagePart::Field {
            name: "Off".to_owned(),
            value,
            tone: Role::Warn,
        };
        match &listed.standing {
            Standing::Changed(_, script) => {
                let what = script.as_deref().unwrap_or("The file");
                parts.push(warn(format!(
                    "{what} is not the one you approved. Turn it on to see what is different."
                )));
            }
            Standing::Broken(why) => parts.push(warn(format!("{}.", self.redacted(why)))),
            Standing::Off(_, Some(why)) => parts.push(warn(format!("{}.", self.redacted(why)))),
            _ => {}
        }
        if let Some(gave_up) = listed.gave_up() {
            parts.push(PagePart::Field {
                name: "Gave up".to_owned(),
                value: self.redacted(&gave_up),
                tone: Role::Warn,
            });
        }
        let automation = listed.standing.automation();
        if let Some(automation) = automation {
            let next = match &listed.standing {
                Standing::On(_) => times(&listed.next, &self.now),
                _ => "Not while it is off".to_owned(),
            };
            parts.push(PagePart::heading("When"));
            if !automation.on.is_empty() {
                let on: Vec<_> = automation.on.iter().map(Schedule::words).collect();
                parts.push(PagePart::field("Runs", on.join("; ")));
                parts.push(PagePart::field("Next", next));
            }
            if !automation.checks.is_empty() {
                let checks: Vec<_> = automation.checks.iter().map(Check::words).collect();
                let mut checks = checks.join("; ");
                let next = listed.entry.check_at;
                if let Some(at) = next.filter(|_| matches!(listed.standing, Standing::On(_))) {
                    checks.push_str(&format!(". Next at {}", clock(at, &self.now)));
                }
                parts.push(PagePart::field("Checks", checks));
            }
            if let Some((at, last)) = &listed.checked {
                let said = format!("{}, {}", clock(*at, &self.now), last.words());
                parts.push(PagePart::Field {
                    name: "Last check".to_owned(),
                    value: self.redacted(&said),
                    tone: match last.problem {
                        Some(_) => Role::Warn,
                        None => Role::Prose,
                    },
                });
            }
        }
        parts.push(PagePart::heading("Last runs"));
        let runs = self.runs(listed);
        match runs.is_empty() {
            true => parts.push(PagePart::note("None yet")),
            false => parts.extend(runs),
        }
        let Some(automation) = automation else {
            return parts;
        };
        let known = self.outlooks.get(&listed.name);
        let outlook =
            known.and_then(|(asked, outlook)| outlook.as_ref().filter(|_| asked == automation));
        match &automation.workflow {
            Some(flow) => {
                parts.push(PagePart::heading("Workflow"));
                parts.extend(self.fields(starting(flow, outlook)));
                if let Some(steps) = steps(outlook) {
                    parts.push(PagePart::heading("Its steps"));
                    parts.push(PagePart::text(self.redacted(&steps)));
                }
            }
            None => {
                parts.push(PagePart::heading("Task"));
                parts.push(PagePart::text(self.redacted(&automation.task)));
            }
        }
        for script in &listed.scripts {
            parts.push(PagePart::heading(format!("Script: {}", script.file)));
            parts.push(PagePart::code(
                self.redacted(&script.text),
                language(&script.file),
            ));
        }
        parts.push(PagePart::heading("Settings"));
        let mut settings = vec![
            field("Folder", shown_path(&automation.cwd, self.home.as_deref())),
            commands(automation, outlook),
            field("Limits", spelled_limits(&automation.limits)),
        ];
        settings.extend(trusts(automation, outlook));
        settings.extend(goes_to(automation, outlook));
        settings.extend(own(automation, outlook));
        parts.extend(self.fields(settings));
        parts
    }

    /// The fields among `lines`.
    fn fields(&self, lines: Vec<QuestionLine>) -> impl Iterator<Item = PagePart> {
        lines.into_iter().filter_map(|line| match line {
            QuestionLine::Field { name, value, warns } => Some(PagePart::Field {
                name,
                value: self.redacted(&value),
                tone: if warns { Role::Warn } else { Role::Prose },
            }),
            _ => None,
        })
    }

    /// The runs that have not ended, and then the last ones that have.
    fn runs(&self, listed: &Listed) -> Vec<PagePart> {
        let entry = |mark: BrowserCell, at, text: String, cost: String, session: Option<String>| {
            let (name, value) = (past(at, &self.now), cost);
            match session {
                Some(id) => PagePart::Entry {
                    mark,
                    name,
                    text: self.redacted(&text),
                    value,
                    action: OPEN.to_owned(),
                    id,
                    label: "Open its session".to_owned(),
                },
                // There is nothing to open, so it is only said.
                None => PagePart::note(format!("{} {name}  {}", mark.text, self.redacted(&text))),
            }
        };
        let going = listed.entry.runs.iter().map(|run| {
            let (mark, said) = match run.needs_you {
                true => (BrowserCell::new("?", Role::Warn), "It waits for you"),
                false => (BrowserCell::new("●", Role::User), "It is at work"),
            };
            let session = run.session.as_ref().map(ToString::to_string);
            let cost = tried(run.nth, run.counted.cost_micros);
            let what = run.fix.as_ref().map(Fix::what);
            let text = about(what, run.item.as_ref(), Some(said.to_owned()));
            entry(mark, run.started, text.unwrap_or_default(), cost, session)
        });
        let ended = listed.log.iter().take(RUNS).map(|line| {
            let mark = match line.outcome {
                Outcome::Completed => BrowserCell::new("✓", Role::User),
                Outcome::Skipped | Outcome::Ignored => BrowserCell::new("–", Role::Faint),
                Outcome::Stopped | Outcome::Failed | Outcome::GaveUp => {
                    BrowserCell::new("×", Role::Alert)
                }
            };
            let said = about(line.what.clone(), line.item.as_ref(), line.how());
            let said = said.unwrap_or_else(|| line.outcome.said().to_owned());
            let session = line.session.as_ref().map(ToString::to_string);
            entry(
                mark,
                line.at,
                said,
                tried(line.nth, line.cost_micros),
                session,
            )
        });
        going.chain(ended).collect()
    }
}

/// What a run cost, after which try it was.
fn tried(nth: Option<u32>, cost: u64) -> String {
    match nth {
        Some(nth) => format!("try {nth}   {}", dollars(cost)),
        None => dollars(cost),
    }
}

/// `how` a run went after `what` failed on GitHub that it is about, with the commit.
fn about(what: Option<String>, item: Option<&RunItem>, how: Option<String>) -> Option<String> {
    let Some(what) = what else {
        return how;
    };
    let what = match item {
        Some(item) => format!("{what} on {}", short(&item.id)),
        None => what,
    };
    Some(match how {
        Some(how) => format!("{what}: {how}"),
        None => what,
    })
}

impl BrowserSource for Shown {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        let listed = self.all.get(row);
        listed.map_or_else(Vec::new, |listed| self.details(listed))
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |listed: &Listed| {
            let automation = listed.standing.automation();
            listed.name.contains(&text)
                || automation.is_some_and(|read| read.description.to_lowercase().contains(&text))
        };
        let found = self.all.iter().enumerate();
        found
            .filter(|(_, listed)| says(listed))
            .map(|(row, _)| row)
            .collect()
    }
}

/// The page while it is up.
struct Up<'a> {
    automations: &'a Automations,
    page: Box<dyn OpenPage>,
    shown: Shown,
    /// When the runs were last looked at.
    settled: Instant,
}

impl Up<'_> {
    /// Do what the owner asks for until they close the page, or go to the session of a run,
    /// which is returned.
    async fn attend(mut self) -> Option<String> {
        let mut tick = tokio::time::interval(REFRESH);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let act = tokio::select! {
                act = self.page.next() => act?,
                _ = tick.tick() => {
                    self.learn().await;
                    self.refresh(self.settled.elapsed() >= SETTLE).await;
                    continue;
                }
            };
            let name = act.row().unwrap_or_default().to_owned();
            match act.action.as_str() {
                OPEN => return Some(name),
                RUN => self.start(&name).await,
                ON => self.turn_on(&name).await,
                OFF => {
                    let off = self.automations.turn_off(&name).await;
                    let what = format!("{name} was not turned off");
                    self.say(&what, off.map(|_| format!("{name} is off"))).await;
                }
                DELETE => self.delete(&name).await,
                _ => {}
            }
            self.refresh(true).await;
        }
    }

    /// Ask what a run of one more of them would be.
    async fn learn(&mut self) {
        if let Some(automation) = self.shown.unknown().cloned() {
            let outlook = self.automations.desk.outlook(&automation).await.ok();
            let name = automation.name.clone();
            self.shown.outlooks.insert(name, (automation, outlook));
            // The page has the ones from before.
            self.page.show(self.shown.page());
        }
    }

    /// Show them as they are now. What is up stays when they cannot be read.
    async fn refresh(&mut self, settles: bool) {
        if settles {
            self.settled = Instant::now();
        }
        let outlooks = self.shown.outlooks.clone();
        let redact = Arc::clone(&self.shown.redact);
        if let Ok(shown) = Shown::read(self.automations, outlooks, redact, settles).await {
            if self.shown.differs(&shown) {
                self.page.show(shown.page());
            }
            self.shown = shown;
        }
    }

    /// Say that it is `done`, or why `what` did not work.
    async fn say(&self, what: &str, done: std::result::Result<String, String>) {
        match done {
            Ok(done) => self.page.say(&done),
            Err(why) => self.failed(what, &why).await,
        }
    }

    async fn start(&mut self, name: &str) {
        let now = ZonedDateTime::now();
        let mut started = self.automations.run(name, false, &now).await;
        if let Err(NotStarted::Full(why)) = &started {
            let question = PageQuestion::new(format!("Run {name} anyway?"))
                .with_text(vec![PagePart::text(why.clone())])
                .with_choices(vec![PageChoice::new("Run anyway"), PageChoice::new("No")]);
            if self.page.ask(question).await != Some(PageAnswer::Chosen(0)) {
                return;
            }
            started = self
                .automations
                .run(name, true, &ZonedDateTime::now())
                .await;
        }
        match started {
            Ok(_) => self.page.say(&format!("{name} has started")),
            Err(NotStarted::Full(why) | NotStarted::Kept(why)) => {
                self.failed(&format!("{name} did not start"), &why).await;
            }
        }
    }

    /// Say that something did not work, and why, until the owner has read it. One line under
    /// the list would cut it off, and go away with the next key.
    async fn failed(&self, what: &str, why: &str) {
        let why = sentence(&self.shown.redacted(why));
        let question = PageQuestion::new(what)
            .with_error(Some(why))
            .with_choices(vec![PageChoice::new("Close")]);
        self.page.ask(question).await;
    }

    /// Show all of it, and turn it on when the owner says so.
    async fn turn_on(&mut self, name: &str) {
        let what = format!("{name} was not turned on");
        let proposal = self.automations.saved(name, &ZonedDateTime::now()).await;
        let proposal = match proposal {
            Ok(proposal) => proposal,
            Err(why) => return self.failed(&what, &why).await,
        };
        let choices = vec![PageChoice::new("Turn on"), PageChoice::new("No")];
        let question = PageQuestion::new("")
            .with_choices(choices)
            .with_page(Some(Box::new(proposal.page().clone())));
        if self.page.ask(question).await != Some(PageAnswer::Chosen(0)) {
            return;
        }
        let now = ZonedDateTime::now();
        let on = self.automations.turn_on(&proposal, &now).await;
        let on = on.map(|next| format!("{name} is on. {next}"));
        self.say(&what, on).await;
    }

    async fn delete(&mut self, name: &str) {
        let question = PageQuestion::new(format!("Delete {name}?"))
            .with_text(vec![PagePart::note("Its sessions stay.")])
            .with_choices(vec![PageChoice::new("Keep it"), PageChoice::new("Delete")]);
        if self.page.ask(question).await == Some(PageAnswer::Chosen(1)) {
            let removed = self.automations.remove(name).await;
            let removed = removed.map(|()| format!("{name} was deleted"));
            self.say(&format!("{name} was not deleted"), removed).await;
        }
    }
}

/// `why` as a sentence of its own.
fn sentence(why: &str) -> String {
    let mut chars = why.chars();
    let first = chars.next().map(char::to_uppercase);
    let mut said: String = first.into_iter().flatten().chain(chars).collect();
    if !said.ends_with(['.', '!', '?']) {
        said.push('.');
    }
    said
}

#[cfg(test)]
mod tests;
