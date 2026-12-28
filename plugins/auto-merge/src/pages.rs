//! What `/auto-merge status` shows: the session's pull requests, and one of them with what is in
//! its way.

use std::sync::Arc;

use servo_agent_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    FrontendServices, OpenPage, Page, PageAct, PageAction, PageKey, PagePart, Role, SessionHandle,
    Sheet,
};

use crate::adornment::{Mark, in_order};
use crate::brief::checks_say;
use crate::form::{self, For, NAME};
use crate::pull::{Pull, Stands, Talk, Thread};
use crate::settings::Limits;
use crate::slash;
use crate::track::{Cause, Followed, State, Track};
use crate::work::{Way, shown};

const OPEN: &str = "open";
const MERGE: &str = "merge";
const SETTINGS: &str = "settings";
const STOP: &str = "stop";
const START: &str = "start";
const GO_ON: &str = "continue";
const HAND: &str = "hand";

type Said<T> = Result<T, String>;

/// What a pull request waits for, or what Servo does with it.
pub(crate) fn waits(state: &State, pull: &Pull) -> String {
    stands(state, pull, "Auto-Merge is off")
}

/// The same, with `off` for one that Servo does not look after.
fn stands(state: &State, pull: &Pull, off: &str) -> String {
    let Some(followed) = state.kept.followed.get(&pull.number) else {
        return match pull.is_open() {
            true => match pull.waits_for() {
                Some(why) => format!("{why}, {off}"),
                None => format!("ready, {off}"),
            },
            false => pull.state.name().to_owned(),
        };
    };
    if let Some(why) = &followed.paused {
        return format!("paused: {why}");
    }
    let running = state
        .running
        .as_ref()
        .filter(|run| run.number == pull.number);
    if let Some(fix) = followed.fixes.last().filter(|_| running.is_some()) {
        let causes: Vec<String> = fix.causes.iter().map(Cause::says).collect();
        return format!("fixing {}", causes.join(", "));
    }
    if followed.merges.is_some() {
        return "GitHub is merging it".to_owned();
    }
    match pull.waits_for() {
        Some(why) => why,
        None if followed.put_off.is_some() => "ready, you said not yet".to_owned(),
        None => "ready to merge".to_owned(),
    }
}

/// One line of a page, with what can be read of it.
struct Line {
    row: BrowserRow,
    parts: Vec<PagePart>,
}

/// The rows of a page and what is behind them.
struct Lines(Vec<Vec<PagePart>>);

impl BrowserSource for Lines {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        self.0.get(row).cloned().unwrap_or_default()
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let has = |parts: &Vec<PagePart>| format!("{parts:?}").to_lowercase().contains(&text);
        let rows = self.0.iter().enumerate();
        rows.filter(|(_, parts)| has(parts))
            .map(|(at, _)| at)
            .collect()
    }
}

fn page(title: String, lines: Vec<Line>, columns: usize, actions: Vec<PageAction>) -> Page {
    let (rows, parts): (Vec<_>, Vec<_>) =
        lines.into_iter().map(|line| (line.row, line.parts)).unzip();
    let view = BrowserView::new("", (0..columns).collect());
    let names = (0..columns).map(|_| BrowserColumn::new("")).collect();
    let browser = Browser::new(vec![view], names, rows).with_actions(actions);
    let empty = vec![
        PagePart::text("This session has no pull request yet."),
        PagePart::text(""),
        PagePart::note("/auto-merge has the model prepare one."),
    ];
    Page::browser(title, browser.with_empty(empty), Lines(parts))
}

fn action(id: &str, key: char, label: &str) -> PageAction {
    PageAction::new(id, Some(PageKey::Letter(key)), label)
}

/// The session's pull requests, one line each.
fn list(state: &State, limits: Limits) -> Page {
    let pulls = in_order(state);
    let lines = pulls.iter().map(|pull| {
        let marks: Vec<String> = Mark::of(pull).into_iter().map(Mark::sign).collect();
        let mark = Mark::of(pull).first().copied();
        let tone = mark.map_or(Role::Faint, Mark::tone);
        let mark = BrowserCell::new(marks.first().cloned().unwrap_or_default(), tone);
        let row = BrowserRow::new(format!("#{} {}", pull.number, pull.title), mark, vec![0])
            .with_id(pull.number.to_string())
            // Beside the titles there is room for one word.
            .with_cells(vec![BrowserCell::new(stands(state, pull, "off"), Role::Dim)])
            .with_sheets(vec![Sheet::Details])
            .with_actions(vec![PageAction::new(OPEN, Some(PageKey::Enter), "Open")]);
        Line {
            row,
            parts: about(state, pull, limits),
        }
    });
    page(format!("{NAME} status"), lines.collect(), 1, Vec::new())
}

/// What stands beside a pull request in the list.
fn about(state: &State, pull: &Pull, limits: Limits) -> Vec<PagePart> {
    let mut parts = Vec::new();
    if let Some(repository) = &state.repository {
        parts.push(PagePart::note(repository.pull_url(pull.number)));
        parts.push(PagePart::text(""));
    }
    let talk = state.talks.get(&pull.number);
    for (name, _, says) in in_the_way(pull, talk) {
        parts.push(PagePart::field(name, says));
    }
    parts.push(PagePart::field("State", waits(state, pull)));
    if let Some(followed) = state.kept.followed.get(&pull.number) {
        parts.push(PagePart::text(""));
        parts.push(PagePart::text(capital(&followed.settings.says())));
        parts.push(PagePart::note(used(followed, limits)));
    }
    parts
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters
        .next()
        .map(|letter| letter.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

fn used(followed: &Followed, limits: Limits) -> String {
    format!(
        "{} of {} fixes and ${:.2} of ${:.2} used before Servo pauses",
        followed.counted,
        limits.fixes,
        followed.cost as f64 / 1_000_000.0,
        limits.cost
    )
}

/// What has to be in order before a merge: each with its sign, and how it stands.
fn in_the_way(pull: &Pull, talk: Option<&Talk>) -> Vec<(&'static str, BrowserCell, String)> {
    let fine = || BrowserCell::new("✓", Role::User);
    let wrong = || BrowserCell::new("▲", Role::Warn);
    let waits = || BrowserCell::new("○", Role::Dim);
    let checks = match () {
        () if pull.failed().next().is_some() => wrong(),
        () if pull.runs() => waits(),
        () => fine(),
    };
    let comments = match (pull.threads, talk.map(|talk| talk.threads.as_slice())) {
        (0, _) => "none open".to_owned(),
        (count, Some(threads @ [first, ..])) if threads.len() == 1 => {
            let by = first.notes.first().map(|note| note.by.name.clone());
            format!("{count} open, by @{}", by.unwrap_or_default())
        }
        (count, _) => format!("{count} open"),
    };
    let base = crate::pull::line(&pull.base, 60);
    let (merges, conflicts) = match pull.merges {
        Some(true) => (fine(), format!("none with {base}")),
        Some(false) => (wrong(), format!("with {base}")),
        None => (waits(), "GitHub is checking".to_owned()),
    };
    let mut all = vec![
        ("Checks", checks, checks_say(pull)),
        (
            "Comments",
            if pull.threads == 0 { fine() } else { wrong() },
            comments,
        ),
        ("Conflicts", merges, conflicts),
    ];
    let review = if pull.review.wants_changes {
        Some((wrong(), "asks for changes"))
    } else if pull.review.required || pull.review.asked > 0 {
        Some((waits(), "waited for"))
    } else {
        None
    };
    if let Some((mark, says)) = review {
        all.push(("Review", mark, says.to_owned()));
    }
    all
}

/// Everything about one pull request.
fn progress(state: &State, strangers: &[Thread], number: u64, limits: Limits) -> Option<Page> {
    let pull = state.pulls.get(&number)?;
    let followed = state.kept.followed.get(&number);
    let talk = state.talks.get(&number);
    let mut lines: Vec<Line> = Vec::new();
    let label = |lines: &mut Vec<Line>, name: &str| {
        let row = BrowserRow::new(name, BrowserCell::default(), vec![0]);
        lines.push(Line {
            row: row.with_kind(BrowserRowKind::Label),
            parts: Vec::new(),
        });
        lines.len() - 1
    };
    let line = |under: usize, id: String, text: String, mark: BrowserCell, says: String, parts| {
        let row = BrowserRow::new(text, mark, vec![0])
            .with_id(id)
            .with_under(Some(under))
            .with_sheets(vec![Sheet::Details])
            .with_cells(vec![BrowserCell::new(says, Role::Dim)]);
        Line { row, parts }
    };
    let top = label(&mut lines, "Pull request");
    lines.push(line(
        top,
        "pull".to_owned(),
        format!("#{number} into {}", crate::pull::line(&pull.base, 60)),
        BrowserCell::new("●", pull.state.role()),
        waits(state, pull),
        about(state, pull, limits),
    ));
    if pull.is_open() {
        let top = label(&mut lines, "Before it can merge");
        for (name, mark, says) in in_the_way(pull, talk) {
            let parts = match name {
                "Checks" => checks(pull),
                "Comments" => talk.map(comments).unwrap_or_default(),
                _ => vec![PagePart::text(capital(&says))],
            };
            lines.push(line(
                top,
                name.to_owned(),
                name.to_owned(),
                mark,
                says,
                parts,
            ));
        }
        for thread in strangers {
            let by = thread.notes.last().map(|note| note.by.name.clone());
            let mut one = line(
                top,
                thread.id.clone(),
                format!("@{}: {}", by.unwrap_or_default(), thread.place()),
                BrowserCell::new("❝", Role::Warn),
                "not given to the model".to_owned(),
                said(thread),
            );
            one.row.actions = vec![action(HAND, 'h', "Have it fixed")];
            lines.push(one);
        }
    }
    if let Some(followed) = followed {
        let top = label(&mut lines, "Fixes");
        let running = state.running.as_ref();
        let works = running.is_some_and(|run| run.number == number);
        if followed.fixes.is_empty() {
            let none = "None yet".to_owned();
            lines.push(line(
                top,
                "none".to_owned(),
                none,
                BrowserCell::default(),
                String::new(),
                Vec::new(),
            ));
        }
        for (at, fix) in followed.fixes.iter().enumerate() {
            let causes: Vec<String> = fix.causes.iter().map(Cause::says).collect();
            let causes = causes.join(", ");
            let (id, message) = match fix.commits.first() {
                Some((id, message)) => (id.clone(), message.clone()),
                None if fix.over => (String::new(), "No commit".to_owned()),
                None if works => (String::new(), "Working on it".to_owned()),
                None => (String::new(), "Not pushed".to_owned()),
            };
            let mut parts = vec![PagePart::text(shown(fix))];
            for (id, answer) in &fix.answers {
                parts.push(PagePart::field(id.clone(), answer.clone()));
            }
            let mark = match (fix.over, fix.commits.is_empty()) {
                (true, false) => BrowserCell::new("✓", Role::User),
                _ => BrowserCell::new("○", Role::Dim),
            };
            let text = format!("{id} {message}").trim().to_owned();
            lines.push(line(
                top,
                format!("fix-{at}"),
                text,
                mark,
                // A narrow row has room for one of them, and the commit says more.
                if fix.commits.is_empty() {
                    causes
                } else {
                    String::new()
                },
                parts,
            ));
        }
        let top = label(&mut lines, "Settings for this pull request");
        lines.push(line(
            top,
            "settings".to_owned(),
            capital(&followed.settings.says()),
            BrowserCell::default(),
            String::new(),
            vec![PagePart::text(used(followed, limits))],
        ));
    }
    let actions = match followed {
        None if pull.is_open() => vec![action(START, 's', "Turn on Auto-Merge")],
        None => Vec::new(),
        Some(followed) => {
            let ready = pull.is_ready() && followed.merges.is_none();
            [
                followed
                    .paused
                    .is_some()
                    .then(|| action(GO_ON, 'c', "Continue")),
                (ready && followed.paused.is_none()).then(|| action(MERGE, 'm', "Merge")),
                Some(action(SETTINGS, 'e', "Settings")),
                Some(action(STOP, 'x', "Stop")),
            ]
            .into_iter()
            .flatten()
            .collect()
        }
    };
    let title = format!("{NAME} #{number} {}", pull.title);
    Some(page(title, lines, 1, actions))
}

fn checks(pull: &Pull) -> Vec<PagePart> {
    let mut checks: Vec<_> = pull.checks.iter().collect();
    checks.sort_by_key(|check| match check.stands {
        Stands::Failed => 0,
        Stands::Runs => 1,
        Stands::Passed => 2,
    });
    let mut parts = Vec::new();
    for check in checks {
        let (says, tone) = match check.stands {
            Stands::Failed => ("failed", Role::Alert),
            Stands::Runs => ("running", Role::Accent),
            Stands::Passed => ("passed", Role::User),
        };
        parts.push(PagePart::Field {
            name: check.name.clone(),
            value: says.to_owned(),
            tone,
        });
        if let Some(url) = check
            .url
            .as_ref()
            .filter(|_| check.stands == Stands::Failed)
        {
            parts.push(PagePart::note(url.clone()));
        }
    }
    if parts.is_empty() {
        parts.push(PagePart::note("GitHub has no checks for its last commit."));
    }
    parts
}

fn comments(talk: &Talk) -> Vec<PagePart> {
    if talk.threads.is_empty() {
        return vec![PagePart::note("No review comment is open.")];
    }
    talk.threads.iter().flat_map(said).collect()
}

fn said(thread: &Thread) -> Vec<PagePart> {
    let mut parts = vec![PagePart::heading(thread.place())];
    for note in &thread.notes {
        parts.push(PagePart::note(format!("@{}", note.by.name)));
        parts.push(PagePart::text(servo_agent_sdk::display_safe(
            note.text.trim(),
        )));
    }
    parts
}

/// Show the session's pull requests, or the one with `number`.
pub(crate) async fn status(
    track: &Arc<Track>,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    number: Option<u64>,
) -> Said<()> {
    let known: Vec<u64> = {
        let state = track.state();
        in_order(&state).iter().map(|pull| pull.number).collect()
    };
    if let Some(number) = number.filter(|number| !known.contains(number)) {
        return Err(format!("#{number} is not a pull request of this session"));
    }
    // One alone needs no list.
    let one = number.or(match known.as_slice() {
        [one] => Some(*one),
        _ => None,
    });
    let limits = track.hub.config().limits;
    let first = match one {
        Some(number) => draw(track, number, limits).ok_or("it is gone")?,
        None => list(&track.state(), limits),
    };
    let Ok(page) = services.open_page(first).await else {
        services.print(&printed(&track.state(), one, limits));
        return Ok(());
    };
    services.done();
    match one {
        Some(number) => {
            talk(track, number).await;
            attend(page, track, services, session, number).await;
        }
        None => choose(page, track, services, session).await,
    }
    Ok(())
}

fn draw(track: &Track, number: u64, limits: Limits) -> Option<Page> {
    let strangers = track.strangers(number);
    progress(&track.state(), &strangers, number, limits)
}

/// Read what was said on one that the plugin does not look after itself.
async fn talk(track: &Arc<Track>, number: u64) {
    let Ok((reader, repository)) = track.able().await else {
        return;
    };
    let on_github = repository.host == "github.com";
    if let Ok(talk) = crate::pull::talk(&*reader, number, on_github).await {
        track.update(|state| state.talks.insert(number, talk));
    }
}

async fn choose(
    page: Box<dyn OpenPage>,
    track: &Arc<Track>,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
) {
    let mut changes = track.changes();
    let limits = track.hub.config().limits;
    loop {
        let act = tokio::select! {
            act = page.next() => act,
            _ = changes.changed() => {
                page.show(list(&track.state(), limits));
                continue;
            }
        };
        let Some(act) = act else {
            return;
        };
        let Some(number) = act.row().and_then(|row| row.parse().ok()) else {
            continue;
        };
        if let Some(one) = draw(track, number, limits)
            && let Ok(over) = services.open_page(one).await
        {
            talk(track, number).await;
            attend(over, track, services, session, number).await;
            page.show(list(&track.state(), limits));
        }
    }
}

/// Keep the page of `number` as things are, and do what the owner does there.
async fn attend(
    page: Box<dyn OpenPage>,
    track: &Arc<Track>,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    number: u64,
) {
    let limits = track.hub.config().limits;
    let mut changes = track.changes();
    loop {
        if let Some(now) = draw(track, number, limits) {
            page.show(now);
        }
        let act = tokio::select! {
            act = page.next() => act,
            _ = changes.changed() => continue,
        };
        let Some(act) = act else {
            return;
        };
        match do_it(&*page, track, services, session, number, &act).await {
            Ok(true) => return,
            Ok(false) => {}
            Err(problem) => page.say(&track.ctx.redact(&problem)),
        }
    }
}

/// Do what was asked for on the page. Says whether the page is over.
async fn do_it(
    page: &dyn OpenPage,
    track: &Arc<Track>,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    number: u64,
    act: &PageAct,
) -> Said<bool> {
    let gh = track.can_write().await;
    match act.action.as_str() {
        MERGE => {
            track.merge_now(number);
            page.say(&format!("Merging #{number}"));
        }
        SETTINGS => {
            let Some((followed, _)) = track.both(number) else {
                return Ok(false);
            };
            if let Some(settings) =
                form::settings(page, followed.settings, For::One(number), gh).await
            {
                track.change(number, settings);
                page.say(&format!("Saved for #{number}. Your defaults are as before"));
            }
        }
        STOP => {
            slash::stop(track, session, number).await;
            return Ok(true);
        }
        GO_ON => track.go_on(number).await?,
        HAND => {
            if let Some(node) = act.row() {
                track.hand_over(number, node);
                page.say("The model gets it with the next fix");
            }
        }
        START => {
            let start = track.hub.config().defaults.unwrap_or_default();
            let Some(settings) = form::settings(page, start, For::One(number), gh).await else {
                return Ok(false);
            };
            let (reader, repository) = track.able().await?;
            let way = Way { reader, repository };
            slash::follow(track, services, &way, number, settings).await?;
        }
        _ => {}
    }
    Ok(false)
}

/// The same as text, for where there is no screen.
fn printed(state: &State, one: Option<u64>, limits: Limits) -> String {
    let mut text = String::new();
    for pull in in_order(state) {
        if one.is_some_and(|one| one != pull.number) {
            continue;
        }
        let number = pull.number;
        text.push_str(&format!(
            "**#{number}** {}: {}\n",
            pull.title,
            waits(state, pull)
        ));
        if one.is_none() {
            continue;
        }
        if let Some(repository) = &state.repository {
            text.push_str(&format!("\n{}\n", repository.pull_url(number)));
        }
        if pull.is_open() {
            text.push('\n');
            for (name, _, says) in in_the_way(pull, state.talks.get(&number)) {
                text.push_str(&format!("- {name}: {says}\n"));
            }
        }
        if let Some(followed) = state.kept.followed.get(&number) {
            for fix in &followed.fixes {
                text.push_str(&format!("- {}\n", shown(fix)));
            }
            text.push_str(&format!(
                "\n{}\n\n{}\n",
                capital(&followed.settings.says()),
                used(followed, limits)
            ));
        }
    }
    if text.is_empty() {
        text.push_str("This session has no pull request yet.");
    }
    text
}

#[cfg(test)]
mod tests;
