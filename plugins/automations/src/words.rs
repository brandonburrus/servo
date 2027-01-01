//! How an automation reads: its settings as sentences, its times, and what a change changes.
//!
//! The page the owner approves, `/automation`, `servo automation show`, and what the model is
//! told are all made from this, so none of them can leave out what another one says.

use std::path::Path;

use jiff::{Timestamp, ZonedDateTime};
use servo_agent_plugin_sdk::{
    PermissionMode, QuestionLine, QuestionSection, Role, RunOutlook, Runner, check_variable,
    shown_path,
};

use crate::check::Check;
use crate::check::github::Event;
use crate::check::script::Script;
use crate::desk::upcoming;
use crate::file::{Asking, Automation, Flow, GoesTo, Missed, Tell};
use crate::limits::dollars;
use crate::manage::Shown;
use crate::schedule::{Schedule, spelled};
use crate::state::TRIES;

/// Gives a text the color of a role. Nothing that is written to be read by a program or by the
/// model has one.
pub type Paint<'a> = &'a (dyn Fn(Role, &str) -> String + Send + Sync);

/// The [`Paint`] of a text without color.
#[must_use]
pub fn uncolored(_: Role, text: &str) -> String {
    text.to_owned()
}

/// How many of the next times are said.
const TIMES: usize = 3;

/// The lines around a change that are said with it.
const AROUND: usize = 1;

pub(crate) fn field(name: &str, value: impl Into<String>) -> QuestionLine {
    QuestionLine::Field {
        name: name.to_owned(),
        value: value.into(),
        warns: false,
    }
}

pub(crate) fn warning(name: &str, value: impl Into<String>) -> QuestionLine {
    QuestionLine::Field {
        name: name.to_owned(),
        value: value.into(),
        warns: true,
    }
}

pub(crate) fn note(text: impl Into<String>) -> QuestionLine {
    QuestionLine::Note { text: text.into() }
}

/// When a run is next, as a list says it, such as `Mon Dec 28, 09:00`.
pub(crate) fn time(at: &ZonedDateTime, now: &ZonedDateTime) -> String {
    let days = (at.date() - now.date()).get_days();
    match days {
        0 => at.strftime("Today, %H:%M").to_string(),
        1 => at.strftime("Tomorrow, %H:%M").to_string(),
        _ if at.year() == now.year() || (0..180).contains(&days) => {
            at.strftime("%a %b %-d, %H:%M").to_string()
        }
        _ => at.strftime("%b %-d %Y, %H:%M").to_string(),
    }
}

/// When something was, in the time of `now`.
pub(crate) fn past(at: Timestamp, now: &ZonedDateTime) -> String {
    let at = at.to_zoned_datetime(now.time_zone().clone());
    match (now.date() - at.date()).get_days() {
        0 => at.strftime("Today %H:%M").to_string(),
        _ if at.year() == now.year() => at.strftime("%b %-d %H:%M").to_string(),
        _ => at.strftime("%b %-d %Y").to_string(),
    }
}

/// The time of day of something today, and with its day when it is not.
pub(crate) fn clock(at: Timestamp, now: &ZonedDateTime) -> String {
    let at = at.to_zoned_datetime(now.time_zone().clone());
    match at.date() == now.date() {
        true => at.strftime("%H:%M").to_string(),
        false => at.strftime("%H:%M on %b %-d").to_string(),
    }
}

/// `times` in one line, with the time of day once when it is the same for all.
pub(crate) fn times(times: &[ZonedDateTime], now: &ZonedDateTime) -> String {
    let same = times
        .windows(2)
        .all(|pair| pair[0].time() == pair[1].time());
    let day = |at: &ZonedDateTime| match at.year() == now.year() {
        true => at.strftime("%a %b %-d").to_string(),
        false => at.strftime("%a %b %-d %Y").to_string(),
    };
    match times {
        [] => "Never: the time has passed".to_owned(),
        [first, ..] if same => {
            let days: Vec<_> = times.iter().map(day).collect();
            format!("{}, at {}", days.join(", "), first.strftime("%H:%M"))
        }
        _ => {
            let each = times.iter();
            let each: Vec<_> = each
                .map(|at| format!("{} {}", day(at), at.strftime("%H:%M")))
                .collect();
            each.join(", ")
        }
    }
}

/// What starts it, in words.
pub(crate) fn when(automation: &Automation) -> String {
    let on = automation.on.iter().map(Schedule::words);
    let on: Vec<_> = on
        .chain(automation.checks.iter().map(Check::words))
        .collect();
    on.join("; ")
}

/// What runs a script, and what an upgrade of that does.
fn runs_with(runner: &Runner) -> String {
    let program = program(runner);
    let Some(package) = &runner.package else {
        return format!("{program}, as it is now. An update of it asks again");
    };
    match package.split_once('@') {
        Some((_, version)) => {
            format!(
                "{program}. An upgrade within {version} is fine, and another version asks again"
            )
        }
        None => format!("{program}. An upgrade of it is fine"),
    }
}

/// The program that `runner` is, in words.
pub(crate) fn program(runner: &Runner) -> String {
    match &runner.package {
        Some(package) => format!("Homebrew {package}"),
        None => runner.program.display().to_string(),
    }
}

/// What the script of a check can reach. `runner` is absent while it is not known.
fn reach(script: &Script, runner: Option<&Runner>, home: Option<&Path>) -> Vec<QuestionLine> {
    let mut lines = Vec::new();
    let secrets = script.secrets.iter();
    let secrets: Vec<_> = secrets
        .map(|name| format!("{name}, as {}", check_variable(name)))
        .collect();
    let secrets = match secrets.is_empty() {
        true => field("Secrets", "None"),
        false => warning("Secrets", secrets.join("; ")),
    };
    if runner.is_some_and(|runner| !runner.confined) {
        lines.push(warning(
            "Sandbox",
            "None here, so it can read, change, and send everything that you can",
        ));
        lines.push(secrets);
    } else {
        lines.push(match script.hosts.is_empty() {
            true => field("Internet", "None"),
            false => {
                let (hosts, which) = (script.hosts.join(", "), "it can send anything it can read");
                warning("Internet", format!("{hosts}, to which {which}"))
            }
        });
        lines.push(secrets);
        let reads: Vec<_> = script
            .reads
            .iter()
            .map(|path| shown_path(path, home))
            .collect();
        lines.push(match reads.is_empty() {
            true => field("Reads", "Its own notes, and nothing else of yours"),
            false => field("Reads", format!("Its own notes, and {}", reads.join(", "))),
        });
        lines.push(field("Writes", "Its own notes only"));
    }
    if let Some(runner) = runner {
        lines.push(field("Runs with", runs_with(runner)));
    }
    lines.push(field(
        "Time",
        "At most 60 seconds. After 5 failures in a row the automation turns off",
    ));
    lines
}

/// How the commands of a run are allowed.
pub(crate) fn commands(automation: &Automation, outlook: Option<&RunOutlook>) -> QuestionLine {
    let mode = outlook.map(|outlook| outlook.permissions);
    if mode.or(automation.permissions) == Some(PermissionMode::All) {
        let all = "Runs every command without asking, except where a rule says to ask";
        return match automation.written.iter().any(|written| written == "on_ask") {
            true => warning("Commands", format!("{all}. {}", asks(automation.on_ask))),
            false => warning("Commands", all),
        };
    }
    if mode.or(automation.permissions) == Some(PermissionMode::Auto) {
        let first = "A model reviews what no rule decides, so it can push without asking you. \
                     What it flags is refused";
        return warning(
            "Commands",
            match automation.on_ask {
                Asking::Refuse => format!("{first}, because nobody is there to ask"),
                on_ask => format!(
                    "{first}, and asked of you if the run insists. {}",
                    asks(on_ask)
                ),
            },
        );
    }
    if mode.or(automation.permissions).is_none() {
        // The owner's own mode, which is not known here.
        let asked = asks(automation.on_ask);
        return field(
            "Commands",
            format!("As your own permission mode says. {asked}"),
        );
    }
    let first = match automation.on_ask {
        Asking::Refuse => "Runs what a rule allows",
        _ => "Asks you first, unless a rule allows it",
    };
    field("Commands", format!("{first}. {}", asks(automation.on_ask)))
}

/// What becomes of a command that is asked about.
fn asks(on_ask: Asking) -> String {
    match on_ask {
        Asking::Refuse => "Refuses what would be asked, because nobody is there".to_owned(),
        Asking::Wait => "Waits for your answer, however long that takes".to_owned(),
        Asking::After(time) => {
            let time = spelled(time).replace("1 day", "24 hours");
            format!("Waits up to {time} for your answer, then takes it as no")
        }
    }
}

/// The settings of the session and of what the owner is told: those that the file has, and
/// those that it leaves at the default.
fn set(
    automation: &Automation,
    outlook: Option<&RunOutlook>,
) -> (Vec<QuestionLine>, Vec<QuestionLine>) {
    let mut own = Vec::new();
    let mut left = Vec::new();
    // Where the settings go that a file can leave out.
    let mut say = |key: &str, line: QuestionLine| match automation
        .written
        .iter()
        .any(|written| written == key)
    {
        true => own.push(line),
        false => left.push(line),
    };
    let session = match (&automation.goes_to, automation.worktree) {
        (GoesTo::New, true) => Some("A new one for each run, in a worktree of its own"),
        (GoesTo::New, false) => Some("A new one for each run, without a worktree"),
        // Where it goes is said with when it starts, and a session that is there has its place.
        (GoesTo::Session(_), _) => None,
        (_, true) => Some("A new one gets a worktree of its own"),
        (_, false) => Some("A new one gets no worktree"),
    };
    if let Some(session) = session {
        say("worktree", field("Session", session));
    }
    let model = outlook.map(|outlook| outlook.model.as_str());
    let model = match (&automation.model, model) {
        (Some(model), _) => model.clone(),
        (None, Some(model)) if matches!(automation.goes_to, GoesTo::Session(_)) => {
            format!("The session's: {model}")
        }
        (None, Some(model)) => format!("Yours: {model}"),
        (None, None) => "Yours".to_owned(),
    };
    say("model", field("Model", model));
    if let Some(effort) = &automation.effort {
        say("effort", field("Effort", effort.to_string()));
    }
    if let Some(agent) = &automation.agent {
        let agent = format!("{agent}. When its definition changes, the automation stops");
        say("agent", field("Agent", agent));
    }
    let tells = match automation.tell {
        Tell::Always => "About each run, problems, and questions",
        Tell::Problems => "About problems and questions",
        Tell::Never if is_fixing(automation) => "About questions, and when it gives up on a branch",
        Tell::Never => "About questions only",
    };
    say("tell", field("Tells you", tells));
    (own, left)
}

/// Whether it runs for checks that fail on GitHub.
fn is_fixing(automation: &Automation) -> bool {
    let mut watched = automation.checks.iter().filter_map(Check::github);
    watched.any(|watch| watch.event == Event::CiFailed)
}

/// Where its runs go, unless each has a session of its own.
pub(crate) fn goes_to(automation: &Automation, outlook: Option<&RunOutlook>) -> Vec<QuestionLine> {
    match &automation.goes_to {
        GoesTo::New => Vec::new(),
        GoesTo::Continue => vec![field(
            "Goes to",
            "One session, which each run goes on in. It keeps all that earlier runs read",
        )],
        GoesTo::Session(session) => {
            let title = outlook.and_then(|outlook| outlook.title.clone());
            let title = title.unwrap_or_else(|| session.to_string());
            vec![warning(
                "Goes to",
                format!(
                    "Your session \"{title}\". A run there follows the stricter permissions of \
                     the two"
                ),
            )]
        }
        GoesTo::Dispatch => {
            let model = outlook.map(|outlook| outlook.small_model.as_str());
            let model = model.filter(|model| !model.is_empty());
            vec![
                field(
                    "Goes to",
                    "A small model picks: one of its last 20 sessions, a new one, or none",
                ),
                field(
                    "Picked by",
                    format!(
                        "{}, at most 100 times a day",
                        model.unwrap_or("Your model for summaries")
                    ),
                ),
            ]
        }
    }
}

/// The workflow that a run starts, with its limits when they are known.
pub(crate) fn starting(flow: &Flow, outlook: Option<&RunOutlook>) -> Vec<QuestionLine> {
    let mut lines = vec![field(
        "Starts",
        format!("{}. When its files change, the automation stops", flow.name),
    )];
    if !flow.inputs.is_empty() {
        lines.push(field("Inputs", flow.given()));
    }
    let Some(known) = outlook.and_then(|outlook| outlook.workflow.as_ref()) else {
        return lines;
    };
    lines.push(field("Its limits", known.limits.as_str()));
    if let Some(progress) = &known.progress {
        lines.push(field("Looks in", progress.as_str()));
    }
    lines
}

/// The steps of the workflow that a run starts, when they are known.
pub(crate) fn steps(outlook: Option<&RunOutlook>) -> Option<String> {
    let known = outlook?.workflow.as_ref()?;
    Some(known.steps.join("\n"))
}

/// Who reviews the commands of its runs, and whose text those get.
pub(crate) fn trusts(automation: &Automation, outlook: Option<&RunOutlook>) -> Vec<QuestionLine> {
    let mut lines = Vec::new();
    if let Some(reviewer) = outlook.and_then(|outlook| outlook.reviewer.as_ref()) {
        let reviewer = format!("{reviewer}. It counts toward the cost");
        lines.push(field("Reviewer", reviewer));
    }
    let watched: Vec<_> = automation.checks.iter().filter_map(Check::github).collect();
    if watched.iter().any(|watch| watch.anyone) {
        let anyone = "Anyone on GitHub, so a stranger can write to this run";
        lines.push(warning("Text from", anyone));
    } else if !watched.is_empty() {
        let writers = "Only people who can write to the repository";
        lines.push(field("Text from", writers));
    }
    lines
}

/// The same settings, as one list.
pub(crate) fn own(automation: &Automation, outlook: Option<&RunOutlook>) -> Vec<QuestionLine> {
    let (own, left) = set(automation, outlook);
    [own, left].concat()
}

/// Everything about `automation`: when it runs, its task, what it may do and cost, and then
/// what its file leaves at the default. `outlook` is what a run of it would be, when that is
/// known.
pub(crate) fn sections(
    automation: &Automation,
    scripts: &[Shown],
    outlook: Option<&RunOutlook>,
    home: Option<&Path>,
    since: Timestamp,
    now: &ZonedDateTime,
) -> Vec<QuestionSection> {
    let (own, left) = set(automation, outlook);
    let missed = match automation.missed {
        Missed::Once => "Runs once, when the computer is awake again",
        Missed::Skip => "Waits for the next time",
    };
    let coming = upcoming(automation, since, now, TIMES);
    let limits = &automation.limits;
    let priced = outlook.is_none_or(|outlook| outlook.priced);
    let mut run = Vec::new();
    let mut day = Vec::new();
    if priced {
        run.push(dollars(limits.cost_micros));
        day.push(dollars(limits.day_cost_micros));
    }
    run.extend(limits.tokens.map(|tokens| format!("{tokens} tokens")));
    day.extend(limits.day_tokens.map(|tokens| format!("{tokens} tokens")));
    let runs = match limits.day_runs {
        1 => "1 run".to_owned(),
        runs => format!("{runs} runs"),
    };

    let mut may = vec![
        field("Folder", shown_path(&automation.cwd, home)),
        commands(automation, outlook),
    ];
    if outlook.is_some_and(|outlook| !outlook.sandboxed) {
        may.push(warning(
            "Sandbox",
            "None here, so its commands can reach everything that you can",
        ));
    }
    may.push(field(
        "Project",
        "Its AGENTS.md, skills, config, and hooks apply, as they are at the time",
    ));
    let fixing = is_fixing(automation);
    let mut others = automation.checks.iter();
    let others = others.any(|check| check.github().is_none_or(|w| w.event != Event::CiFailed));
    if !automation.checks.is_empty() {
        may.push(field(
            "What it gets",
            match others {
                true => "The title, text, and link of what was found, marked as not from you",
                false => "The names of the failed checks and a link, marked as not from you",
            },
        ));
    }
    let mut trusts = trusts(automation, outlook);
    if outlook.is_some_and(|outlook| outlook.reviewer.is_some()) {
        may.insert(2, trusts.remove(0));
    }
    may.extend(trusts);

    let mut starts = Vec::new();
    if !automation.on.is_empty() {
        let on: Vec<_> = automation.on.iter().map(Schedule::words).collect();
        starts.push(field("Runs", on.join("; ")));
        starts.push(field("Next", times(&coming, now)));
        starts.push(field("If missed", missed));
    }
    if !automation.checks.is_empty() {
        let checks = automation.checks.iter().map(|check| match check.github() {
            Some(_) => format!("{}, with the login of your gh", check.words()),
            None => check.words(),
        });
        starts.push(field("Checks", checks.collect::<Vec<_>>().join("; ")));
        starts.push(field(
            "Starts",
            match others {
                true => {
                    "One run for each new thing it finds. What is there at first starts nothing, \
                     and neither does what an automation did"
                }
                false => {
                    "One run for each commit that fails. What has failed already starts nothing"
                }
            },
        ));
    }
    starts.extend(goes_to(automation, outlook));
    if fixing {
        starts.push(field(
            "If it fails",
            format!(
                "After a run pushed a fix, {} gets {} more tries. Then it leaves the branch alone \
                 and tells you",
                match automation.workflow {
                    Some(_) => "it",
                    None => "the same session",
                },
                match TRIES - 1 {
                    2 => "two".to_owned(),
                    more => more.to_string(),
                }
            ),
        ));
    }

    let mut sections = vec![
        QuestionSection::new("When", starts),
        match &automation.workflow {
            Some(flow) => QuestionSection::new("Workflow", starting(flow, outlook)),
            None => QuestionSection::new("Task", vec![QuestionLine::text(&automation.task)]),
        },
    ];
    if let Some(steps) = steps(outlook) {
        let text = vec![QuestionLine::text(steps)];
        sections.push(QuestionSection::new("Its steps", text));
    }
    for script in automation.checks.iter().filter_map(Check::script) {
        let shown = scripts.iter().find(|shown| shown.file == script.file);
        let text = shown.map(|shown| shown.text.clone()).unwrap_or_default();
        let runner = shown.and_then(|shown| shown.runner.as_ref());
        let title = format!("Script: {}", script.file);
        sections.push(QuestionSection::new(
            title,
            vec![QuestionLine::code(text, script.language())],
        ));
        let reach = reach(script, runner, home);
        sections.push(QuestionSection::new("What the script may do", reach));
    }
    let what = match scripts.is_empty() {
        true => "What it may do",
        false => "What a run may do",
    };
    sections.extend([
        QuestionSection::new(what, may),
        QuestionSection::new(
            "What it can cost",
            vec![
                field(
                    "One run",
                    format!("At most {}, then it stops", run.join(" and ")),
                ),
                field(
                    "One day",
                    format!("At most {}, and at most {runs}", day.join(" and ")),
                ),
                field(
                    "Time",
                    format!(
                        "At most {}, without the time it waits for you",
                        spelled(limits.time)
                    ),
                ),
            ],
        ),
    ]);
    if !own.is_empty() {
        sections.push(QuestionSection::new("Settings", own));
    }
    if !left.is_empty() {
        sections.push(QuestionSection::new("Left at the default", left));
    }
    sections
}

/// What is different in `new`, line by line, with a line around each change.
pub(crate) fn changes(old: &str, new: &str) -> Vec<QuestionLine> {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let first = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (olds, news) = (&old[first..], &new[first..]);
    let last = olds.iter().rev().zip(news.iter().rev());
    let last = last.take_while(|(a, b)| a == b).count();
    let (olds, news) = (&olds[..olds.len() - last], &news[..news.len() - last]);

    // Each line with its sign. What is the same is said only beside a change.
    let mut lines: Vec<(char, &str)> = old[..first].iter().map(|line| (' ', *line)).collect();
    lines.extend(between(olds, news));
    lines.extend(old[old.len() - last..].iter().map(|line| (' ', *line)));
    let changed: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, (sign, _))| *sign != ' ')
        .map(|(at, _)| at)
        .collect();
    let mut said = Vec::new();
    let mut before = None;
    for (at, (sign, line)) in lines.iter().enumerate() {
        let next = changed.partition_point(|change| *change + AROUND < at);
        if changed.get(next).is_none_or(|change| *change > at + AROUND) {
            continue;
        }
        if before.is_some_and(|before| before + 1 < at) {
            said.push(note("…"));
        }
        before = Some(at);
        let text = (*line).to_owned();
        said.push(match sign {
            '+' => QuestionLine::Added { text },
            '-' => QuestionLine::Removed { text },
            _ => note(format!("  {text}")),
        });
    }
    said
}

/// The most cells the table of [`between`] may have. Past that all of the old is said to go,
/// and all of the new to come, which is true as well.
const TABLE_MAX: usize = 4_000_000;

/// `old` and `new` as one list, by the longest part that they share.
fn between<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(char, &'a str)> {
    let removed = |lines: &[&'a str]| -> Vec<_> { lines.iter().map(|line| ('-', *line)).collect() };
    let added = |lines: &[&'a str]| -> Vec<_> { lines.iter().map(|line| ('+', *line)).collect() };
    let width = new.len() + 1;
    if old.is_empty() || new.is_empty() || (old.len() + 1) * width > TABLE_MAX {
        return [removed(old), added(new)].concat();
    }
    // How many lines the rests share from each pair of places on.
    let mut shared = vec![0u32; (old.len() + 1) * width];
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            shared[a * width + b] = match old[a] == new[b] {
                true => shared[(a + 1) * width + b + 1] + 1,
                false => shared[(a + 1) * width + b].max(shared[a * width + b + 1]),
            };
        }
    }
    let (mut a, mut b) = (0, 0);
    let mut lines = Vec::new();
    while a < old.len() && b < new.len() {
        if old[a] == new[b] {
            lines.push((' ', old[a]));
            (a, b) = (a + 1, b + 1);
        } else if shared[(a + 1) * width + b] >= shared[a * width + b + 1] {
            lines.push(('-', old[a]));
            a += 1;
        } else {
            lines.push(('+', new[b]));
            b += 1;
        }
    }
    lines.extend(removed(&old[a..]));
    lines.extend(added(&new[b..]));
    lines
}

/// The line that says that an automation is on.
pub(crate) const ON: (&str, &str) = ("State", "On");

/// `sections` as plain text, for a terminal that shows no page and for the model.
///
/// `paint` gives each part its color, once it is known how wide everything is.
pub(crate) fn printed(sections: &[QuestionSection], paint: Paint<'_>) -> String {
    let mut text = String::new();
    for section in sections {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&paint(Role::Heading, &section.title));
        text.push('\n');
        let names = section.lines.iter().filter_map(|line| match line {
            QuestionLine::Field { name, .. } => Some(name.chars().count()),
            _ => None,
        });
        let names = names.max().unwrap_or(0);
        for line in &section.lines {
            let (name, role, said) = match line {
                QuestionLine::Field { name, value, warns } => {
                    let role = match *warns {
                        true => Role::Warn,
                        false if (name.as_str(), value.as_str()) == ON => Role::User,
                        false => Role::Prose,
                    };
                    (Some(name), role, value.clone())
                }
                QuestionLine::Text { text, .. } => (None, Role::Prose, text.clone()),
                QuestionLine::Note { text } => (None, Role::Dim, text.clone()),
                QuestionLine::Added { text } => (None, Role::User, format!("+ {text}")),
                QuestionLine::Removed { text } => (None, Role::Alert, format!("- {text}")),
                _ => continue,
            };
            let name = name.map(|name| format!("{}  ", spelled_out(&format!("{name:names$}"))));
            for (at, line) in said.lines().enumerate() {
                let name = name.as_deref().filter(|_| at == 0).unwrap_or_default();
                let line = spelled_out(line);
                let line = line.trim_end();
                if !name.is_empty() || !line.is_empty() {
                    text.push_str("  ");
                }
                if !name.is_empty() {
                    text.push_str(&paint(Role::Dim, name));
                }
                if !line.is_empty() {
                    text.push_str(&paint(role, line));
                }
                text.push('\n');
            }
        }
    }
    text
}

/// `line` with what cannot be seen, or would act on a terminal, spelled out.
pub(crate) fn spelled_out(line: &str) -> String {
    let mut said = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '\t' => said.push_str("    "),
            c if c.is_control() || servo_agent_plugin_sdk::protocol::is_invisible(c) => {
                said.push_str(&format!("<U+{:04X}>", u32::from(c)));
            }
            c => said.push(c),
        }
    }
    said
}

#[cfg(test)]
mod tests;
