//! The owner tries what starts an automation. Nothing is started, and nothing counts as seen.

use std::time::Instant;

use jiff::ZonedDateTime;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{Role, RunItem};

use crate::check::script::Scripts;
use crate::check::{Around, Check, Source, Tried, try_out};
use crate::desk::{Standing, upcoming};
use crate::file::Automation;
use crate::listing::{Form, Table, document, rfc3339};
use crate::manage::{Automations, Listed, Proposal};
use crate::words::{spelled_out, times};

/// How many of the next times are said.
const TIMES: usize = 3;

/// What an automation would start for now.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Trial {
    /// What was found, and the next times.
    pub text: String,
    /// What did not work, each with the end of what its script said.
    pub problems: Vec<String>,
    /// Whether all of that is a login on GitHub that is missing, which turns nothing off.
    pub needs_login: bool,
}

/// What each check of an automation found.
pub(crate) struct Tries<'a> {
    pub(crate) tried: Vec<(&'a Check, Tried)>,
    /// What did not work, each with the end of what its script said.
    pub(crate) problems: Vec<String>,
    /// Whether all of that is a login on GitHub that is missing.
    needs_login: bool,
}

impl Automations {
    /// What the owner has to be asked about before [`Automations::test`] may run a script of
    /// `name`: one that was not approved, or not as it is now.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or it cannot run as it is.
    pub async fn unseen(
        &self,
        name: &str,
        now: &ZonedDateTime,
    ) -> Result<Option<Proposal>, String> {
        let listed = self.one(name, now).await?;
        let approved = listed.entry.approved.is_some();
        match listed.standing {
            Standing::Broken(why) => Err(why),
            Standing::On(_) => Ok(None),
            Standing::Off(..) if approved => Ok(None),
            Standing::Off(read, _) | Standing::Changed(read, _) => {
                // The others run nothing that the owner has not seen.
                match read.checks.iter().any(|check| check.script().is_some()) {
                    true => self.in_place(name, now).await.map(Some),
                    false => Ok(None),
                }
            }
        }
    }

    /// Ask each check of `name` once, as it was approved, or as the owner has `seen` it.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or what is kept of it cannot be read.
    pub async fn test(
        &self,
        name: &str,
        seen: Option<&Proposal>,
        now: &ZonedDateTime,
        form: Form<'_>,
    ) -> Result<Trial, String> {
        let listed = self.one(name, now).await?;
        let read = listed.standing.automation();
        let automation = read.ok_or_else(|| format!("the file of {name} cannot be read"))?;
        let Tries {
            tried,
            problems,
            needs_login,
        } = self.try_all(&listed, automation, seen, now).await?;
        let since = match listed.entry.on {
            true => listed.entry.since,
            false => now.timestamp(),
        };
        let next = upcoming(automation, since, now, TIMES);
        let text = match form {
            Form::Json => found_json(&tried, &next),
            Form::Text(paint, draw) => {
                let mut text = String::new();
                if !automation.on.is_empty() {
                    text.push_str(&format!("Next: {}\n", times(&next, now)));
                }
                for (check, found) in &tried {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    if automation.checks.len() > 1 {
                        let what = format!("{}\n", spelled_out(&check.short()));
                        text.push_str(&paint(Role::Heading, what.trim_end()));
                        text.push('\n');
                    }
                    text.push_str(&said(check, found, automation));
                    let rows = rows(found);
                    if !rows.is_empty() {
                        text.push('\n');
                        text.push_str(&draw(Table {
                            headers: vec!["STATE", "ID", "TITLE"],
                            rows,
                            nested: false,
                        }));
                    }
                }
                text
            }
        };
        Ok(Trial {
            text,
            needs_login,
            problems,
        })
    }

    /// Ask each check of `automation` once, which is `listed` or a change to it.
    pub(crate) async fn try_all<'a>(
        &self,
        listed: &Listed,
        automation: &'a Automation,
        seen: Option<&Proposal>,
        now: &ZonedDateTime,
    ) -> Result<Tries<'a>, String> {
        let (none, approved) = (Scripts::new(), listed.entry.approved.as_ref());
        let approved = approved.map(|approved| &approved.scripts);
        let scripts = seen.map(|seen| &seen.scripts).or(approved);
        let gh = match listed.entry.approved.as_ref().map(|approved| &approved.gh) {
            Some(Some(gh)) => Some(gh.clone()),
            _ => self.gh_of(automation).await?,
        };
        let store = &self.desk.store;
        let worked = store.read().map_err(|error| error.to_string())?.worked;
        let around = Around {
            name: &listed.name,
            cwd: &automation.cwd,
            host: self.desk.host.as_ref(),
            scripts: scripts.unwrap_or(&none),
            gh: gh.as_deref(),
            worked: &worked,
            now: now.timestamp(),
        };
        let memories = store
            .memories(&listed.name)
            .map_err(|error| error.to_string())?;
        let mut tried = Vec::new();
        let mut problems = Vec::new();
        let mut needs_login = true;
        for check in &automation.checks {
            let began = Instant::now();
            match try_out(check, around, &memories).await {
                Ok(found) => tried.push((check, found)),
                Err(missed) => {
                    needs_login &= missed.login;
                    let mut why = missed.why;
                    if check.script().is_some() {
                        let took = began.elapsed().as_secs_f64();
                        why.push_str(&format!(" after {took:.1} s"));
                    }
                    for line in missed.said.lines() {
                        why.push_str(&format!("\n  {}", spelled_out(line)));
                    }
                    problems.push(why);
                }
            }
        }
        Ok(Tries {
            tried,
            needs_login: needs_login && !problems.is_empty(),
            problems,
        })
    }
}

/// The ID of an item, of which the hash of a commit is cut as git cuts it.
pub(crate) fn short(id: &str) -> &str {
    match id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        true => &id[..7],
        false => id,
    }
}

/// Each thing that was found with its state.
fn each(found: &Tried) -> impl Iterator<Item = (&'static str, &RunItem)> {
    // A script says what is there also before anything is known. Its first check starts nothing.
    let seen = if found.first { "first" } else { "seen" };
    let new = found.new.iter().map(|item| ("new", item));
    new.chain(found.seen.iter().map(move |item| (seen, item)))
}

fn rows(found: &Tried) -> Vec<Vec<(Role, String)>> {
    let items = each(found).map(|(state, item)| {
        let (tone, id, title) = match state {
            "new" => (Role::User, Role::Accent, Role::Prose),
            _ => (Role::Dim, Role::Dim, Role::Dim),
        };
        vec![
            (tone, state.to_owned()),
            (id, spelled_out(&short(&item.id).replace('\n', " "))),
            (title, spelled_out(&item.title.replace('\n', " "))),
        ]
    });
    let ignored = found.passed.iter().map(|why| {
        vec![
            (Role::Dim, "ignored".to_owned()),
            (Role::Dim, "-".to_owned()),
            (Role::Dim, spelled_out(why)),
        ]
    });
    items.chain(ignored).collect()
}

/// How much `check` found, in a line.
fn said(check: &Check, found: &Tried, automation: &Automation) -> String {
    let (new, all) = (found.new.len(), found.new.len() + found.seen.len());
    if found.unsettled {
        let cwd = automation.cwd.display();
        return format!("Files in {cwd} are changing right now. Try again in a moment.\n");
    }
    let listed = matches!(check.source, Source::Script(_) | Source::GitHub(_));
    match (found.first, listed) {
        (true, true) => format!("{all} found. The first check after it is on starts nothing.\n"),
        (true, false) => {
            "Nothing yet. It looks for what is new from the time it is turned on.\n".to_owned()
        }
        _ => format!("{all} found, {new} new\n"),
    }
}

fn found_json(tried: &[(&Check, Tried)], next: &[ZonedDateTime]) -> String {
    let items = tried.iter().flat_map(|(_, found)| each(found));
    let items = items.map(|(state, item)| {
        let mut said = match serde_json::to_value(item) {
            Ok(Value::Object(said)) => said,
            _ => Map::new(),
        };
        said.insert("state".to_owned(), state.into());
        Value::Object(said)
    });
    let next: Vec<_> = next.iter().map(rfc3339).collect();
    document(&json!({ "found": items.collect::<Vec<_>>(), "next": next }))
}

#[cfg(test)]
mod tests;
