//! The lines that set a goal, or change one.

use std::sync::Arc;

use servo_agent_sdk::{
    Browser, BrowserSource, BrowserView, FormField, FrontendServices, OpenPage, Page, PageAnswer,
    PageForm, PagePart, PageQuestion, PermissionVerdict, Result, SessionHandle, Sheet,
};

use crate::goal::{Goal, Wish};
use crate::settings::{Limits, micros};

pub(crate) const NAME: &str = "Goal";

/// A page with nothing on it, for a question that has the whole of it.
struct Nothing;

impl BrowserSource for Nothing {
    fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
        Vec::new()
    }

    fn find(&self, _text: &str) -> Vec<usize> {
        Vec::new()
    }
}

/// Open a page to ask on.
pub(crate) async fn empty(services: &dyn FrontendServices) -> Result<Box<dyn OpenPage>> {
    let browser = Browser::new(
        vec![BrowserView::new("", Vec::new())],
        Vec::new(),
        Vec::new(),
    );
    services
        .open_page(Page::browser(NAME, browser, Nothing))
        .await
}

/// What the lines hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Lines([String; 4]);

impl Lines {
    fn of(wish: &Wish) -> Self {
        Self([
            wish.text.clone(),
            wish.check.clone().unwrap_or_default(),
            amount(wish.most_cost),
            wish.most_turns.to_string(),
        ])
    }

    /// What is asked for, or the line that is wrong and why.
    fn read(&self) -> std::result::Result<Wish, (usize, &'static str)> {
        const NUMBER: &str = "This has to be a number above 0";
        let [text, check, cost, turns] = self.0.each_ref().map(|line| line.trim());
        if text.is_empty() {
            return Err((0, "A goal is needed"));
        }
        let cost = cost.strip_prefix('$').unwrap_or(cost).trim();
        let cost = cost.parse().ok().and_then(micros).ok_or((2, NUMBER))?;
        let turns = turns.parse().ok().filter(|turns| *turns > 0);
        Ok(Wish {
            text: text.to_owned(),
            check: (!check.is_empty()).then(|| check.to_owned()),
            most_cost: cost,
            most_turns: turns.ok_or((3, NUMBER))?,
        })
    }
}

/// Dollars as they are typed, with every digit that counts.
fn amount(micros: u64) -> String {
    let short = format!("{:.2}", micros as f64 / 1_000_000.0);
    match short.parse().ok().and_then(crate::settings::micros) == Some(micros) {
        true => format!("${short}"),
        false => format!("${}", micros as f64 / 1_000_000.0),
    }
}

/// A goal with nothing in it, within `limits`.
pub(crate) fn fresh(text: &str, limits: Limits) -> Wish {
    Wish {
        text: text.to_owned(),
        check: None,
        most_cost: micros(limits.cost).unwrap_or(1),
        most_turns: limits.turns,
    }
}

pub(crate) fn of(goal: &Goal) -> Wish {
    Wish {
        text: goal.text.clone(),
        check: goal.check.clone(),
        most_cost: goal.most_cost,
        most_turns: goal.most_turns,
    }
}

/// Why the owner's own rules keep `check` from being run.
async fn refuses(session: &Arc<dyn SessionHandle>, check: &str) -> Option<String> {
    let said = session.check_permissions(check).await.ok()?;
    (said.verdict == PermissionVerdict::Deny)
        .then(|| "Your permissions don't let this command run".to_owned())
}

/// Ask for a goal of `session`, starting with `wish`. `None` when the owner went back.
pub(crate) async fn ask(
    page: &dyn OpenPage,
    wish: &Wish,
    changes: bool,
    priced: bool,
    session: &Arc<dyn SessionHandle>,
) -> Option<Wish> {
    let mut path = vec![NAME.to_owned()];
    if changes {
        path.push("Change".to_owned());
    }
    let mut lines = Lines::of(wish);
    let mut wrong: Option<(usize, String)> = None;
    loop {
        let cost = match priced {
            true => "In dollars, agents included",
            false => "The price of this model is not known, so only the turns count",
        };
        let about = [
            (NAME, "What has to be true at the end", "all tests pass"),
            (
                "Check",
                "Optional. A command that has to succeed. Servo runs it itself",
                "cargo test",
            ),
            ("Spend at most", cost, ""),
            ("Turns at most", "Every turn that Servo starts counts", ""),
        ];
        let fields = about.iter().zip(&lines.0).enumerate();
        let fields = fields.map(|(at, ((name, hint, example), text))| {
            FormField::new(*name, text.clone())
                .with_hint((*hint).to_owned())
                .with_example((*example).to_owned())
                .with_needed(at == 0)
        });
        let form = PageForm::default()
            .with_fields(fields.collect())
            .with_field(wrong.as_ref().map_or(0, |(at, _)| *at));
        let question = PageQuestion::new("")
            .with_path(path.clone())
            .with_verb(Some(if changes { "Save" } else { "Start" }.to_owned()))
            .with_error(wrong.take().map(|(_, why)| why))
            .with_form(Some(form));
        let PageAnswer::Filled(filled) = page.ask(question).await? else {
            return None;
        };
        for (line, typed) in lines.0.iter_mut().zip(filled.typed) {
            *line = typed;
        }
        match lines.read() {
            Err((at, why)) => wrong = Some((at, why.to_owned())),
            Ok(wish) => match &wish.check {
                Some(check) => match refuses(session, check).await {
                    Some(why) => wrong = Some((1, why)),
                    None => return Some(wish),
                },
                None => return Some(wish),
            },
        }
    }
}

#[cfg(test)]
mod tests;
