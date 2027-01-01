//! What `/goal` shows while there is one: how it stands, and what happened.

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    FrontendServices, OpenPage, Page, PageAct, PageAction, PageKey, PagePart, Role, SessionHandle,
    Sheet,
};

use crate::adornment::tone;
use crate::form::{self, NAME};
use crate::goal::{Goal, Stands};
use crate::slash;
use crate::track::{Hub, Said, Track, now_ms};
use crate::words::{self, dollars, line};

const PAUSE: &str = "pause";
const RESUME: &str = "resume";
const CHANGE: &str = "change";
const END: &str = "end";
const NEW: &str = "new";

/// The rows of the page, each with what is beside it.
#[derive(Default)]
struct Rows {
    rows: Vec<BrowserRow>,
    beside: Vec<Vec<PagePart>>,
}

impl Rows {
    fn add(&mut self, row: BrowserRow, beside: Vec<PagePart>) {
        self.rows.push(row);
        self.beside.push(beside);
    }

    fn label(&mut self, name: &str) -> usize {
        let row = BrowserRow::new(name, BrowserCell::default(), vec![0]);
        self.add(row.with_kind(BrowserRowKind::Label), Vec::new());
        self.rows.len() - 1
    }

    fn line(
        &mut self,
        under: usize,
        id: String,
        text: String,
        [mark, cell]: [BrowserCell; 2],
        beside: Vec<PagePart>,
    ) {
        let row = BrowserRow::new(text, mark, vec![0])
            .with_id(id)
            .with_under(Some(under))
            .with_cells(vec![cell]);
        self.add(row, beside);
    }
}

struct Beside(Vec<Vec<PagePart>>);

impl BrowserSource for Beside {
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

fn dim(text: impl Into<String>) -> BrowserCell {
    BrowserCell::new(text, Role::Dim)
}

/// What there is to know of the goal, beside its row.
fn about(goal: &Goal) -> Vec<PagePart> {
    let mut parts = vec![PagePart::text(goal.text.clone()), PagePart::text("")];
    parts.push(PagePart::Field {
        name: "State".to_owned(),
        value: goal.stands.name().to_owned(),
        tone: tone(goal.stands),
    });
    if !goal.missing.is_empty() {
        parts.push(PagePart::field("Still missing", goal.missing.clone()));
    }
    if let Some(check) = &goal.check {
        parts.push(PagePart::field("Check", check.clone()));
        parts.push(match goal.checked {
            Some(true) => PagePart::Field {
                name: String::new(),
                value: "✓ succeeded when Servo last ran it".to_owned(),
                tone: Role::User,
            },
            Some(false) => PagePart::Field {
                name: String::new(),
                value: "✕ failed when Servo last ran it".to_owned(),
                tone: Role::Alert,
            },
            None => PagePart::Field {
                name: String::new(),
                value: "Servo runs it once the model says that it is done".to_owned(),
                tone: Role::Dim,
            },
        });
    }
    parts.push(PagePart::field("Spent", spent(goal)));
    parts.push(PagePart::field(
        "Turns",
        format!("{} of {}", goal.started, goal.most_turns),
    ));
    parts.push(PagePart::field("Time", words::time(goal.took(now_ms()))));
    parts
}

/// What stands under the goal, where a narrow terminal shows nothing beside it.
fn facts(goal: &Goal) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    if !goal.missing.is_empty() {
        let missing = line(&goal.missing, 200);
        facts.push(("missing", format!("Still missing: {missing}")));
    }
    if let Some(check) = &goal.check {
        let ended = match goal.checked {
            Some(true) => " ✓",
            Some(false) => " ✕",
            None => "",
        };
        facts.push(("check", format!("Check: {}{ended}", line(check, 200))));
    }
    facts.push(("spent", format!("Spent: {}", spent(goal))));
    let turns = format!("Turns: {} of {}", goal.started, goal.most_turns);
    facts.push(("turns", turns));
    facts
}

fn spent(goal: &Goal) -> String {
    match goal.priced {
        true => format!("{} of {}", dollars(goal.spent), dollars(goal.most_cost)),
        false => "not known for this model".to_owned(),
    }
}

/// The page of `goal`, on its last turn when it is just opened.
fn draw(goal: &Goal, opens: bool) -> Page {
    let mut rows = Rows::default();
    let top = rows.label(NAME);
    rows.line(
        top,
        "goal".to_owned(),
        line(&goal.text, 200),
        ["◎", goal.stands.name()].map(|says| BrowserCell::new(says, tone(goal.stands))),
        about(goal),
    );
    for (id, fact) in facts(goal) {
        rows.line(top, id.to_owned(), fact, Default::default(), about(goal));
    }
    let top = rows.label("What happened");
    let first = goal.worked as usize + 1 - goal.turns.len().min(goal.worked as usize);
    for (at, turn) in goal.turns.iter().enumerate() {
        let says = match (turn.says.is_empty(), turn.over) {
            (false, _) => turn.says.clone(),
            (true, true) => "Said nothing".to_owned(),
            (true, false) => "Working on it".to_owned(),
        };
        let mut beside = vec![PagePart::text(says.clone())];
        if !turn.commands.is_empty() {
            beside.push(PagePart::text(""));
        }
        for (what, how) in &turn.commands {
            beside.push(PagePart::Field {
                name: what.clone(),
                value: how.clone(),
                tone: match how.as_str() {
                    "exit code 0" => Role::User,
                    how if how.starts_with("exit code") => Role::Alert,
                    _ => Role::Dim,
                },
            });
        }
        let mark = match turn.over {
            true => dim("◆"),
            false => BrowserCell::new("◆", Role::Accent),
        };
        let number = dim(format!("Turn {}", first + at));
        rows.line(top, turn.id.clone(), says, [mark, number], beside);
    }
    let start = match opens {
        true => rows.rows.len() - 1,
        false => 0,
    };
    let action =
        |id: &str, key: char, label: &str| PageAction::new(id, Some(PageKey::Letter(key)), label);
    let actions = match goal.stands {
        stands if stands.is_over() => vec![action(NEW, 'n', "New goal")],
        stands => {
            let way = match stands.is_live() {
                true => action(PAUSE, 'p', "Pause"),
                false => action(RESUME, 'p', "Resume"),
            };
            vec![way, action(CHANGE, 'e', "Change"), action(END, 'x', "End")]
        }
    };
    let browser = Browser::new(
        vec![BrowserView::new("", vec![0])],
        vec![BrowserColumn::new("")],
        rows.rows,
    );
    let browser = browser.with_actions(actions).with_start(start);
    Page::browser(NAME, browser, Beside(rows.beside))
}

/// Show the goal, and do what the owner does there.
pub(crate) async fn show(
    hub: &Hub,
    track: &Arc<Track>,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
) -> Said<()> {
    let current = || track.state().goal.clone();
    let Some(goal) = current() else {
        return slash::fill(hub, track, services, session).await;
    };
    let Ok(page) = services.open_page(draw(&goal, true)).await else {
        services.print(&printed(&goal));
        return Ok(());
    };
    let mut changes = track.changes();
    loop {
        let act = tokio::select! {
            act = page.next() => act,
            _ = changes.changed() => {
                if let Some(goal) = current() {
                    page.show(draw(&goal, false));
                }
                continue;
            }
        };
        let Some(act) = act else {
            services.done();
            return Ok(());
        };
        if act.action == NEW {
            drop(page);
            return slash::fill(hub, track, services, session).await;
        }
        match do_it(&*page, hub, track, session, &act).await {
            // The question at a limit stands where the prompt is.
            Ok(true) => {
                services.done();
                return Ok(());
            }
            Ok(false) => {}
            Err(problem) => page.say(&track.ctx.redact(&problem)),
        }
    }
}

/// Do what was asked for on the page. Says whether the page is over.
async fn do_it(
    page: &dyn OpenPage,
    hub: &Hub,
    track: &Arc<Track>,
    session: &Arc<dyn SessionHandle>,
    act: &PageAct,
) -> Said<bool> {
    match act.action.as_str() {
        PAUSE => slash::stop(track.pause()?, session).await,
        RESUME => {
            track.resume().await?;
            return Ok(track.stands() == Some(Stands::AtLimit));
        }
        END => slash::stop(track.give_up()?, session).await,
        CHANGE => {
            let goal = track.open().ok_or("The goal is over")?;
            let priced = goal.priced && slash::priced(hub, session);
            let wish = form::ask(page, &form::of(&goal), true, priced, session).await;
            if let Some(wish) = wish.filter(|wish| *wish != form::of(&goal)) {
                track.change(wish)?;
            }
        }
        _ => {}
    }
    Ok(false)
}

/// The same as text, for where there is no screen.
fn printed(goal: &Goal) -> String {
    let mut text = format!("**{}**\n\n- State: {}\n", goal.text, goal.stands.name());
    if !goal.missing.is_empty() {
        text.push_str(&format!("- Still missing: {}\n", goal.missing));
    }
    if let Some(check) = &goal.check {
        text.push_str(&format!("- Check: `{check}`\n"));
    }
    text.push_str(&format!(
        "- Spent: {}\n- Turns: {} of {}\n",
        spent(goal),
        goal.started,
        goal.most_turns
    ));
    text
}

#[cfg(test)]
mod tests;
