//! `servo session rm`: deleting sessions for good, once a person has read what goes.

use std::collections::BTreeSet;
use std::io::{self, IsTerminal as _};

use servo_agent_core::SessionStore;
use servo_agent_plugin_sdk::{Deletion, readable_size};

use super::{fail, store};
use crate::app::Given;
use crate::args::Fail;
use crate::out::Out;
use crate::table::printable;
use crate::worktree_cmd::{Ask, on_terminal};
use crate::{deleting, style};

/// Delete the sessions that `ids` name. They are shown and agreed to together, so when one
/// cannot be deleted none is.
pub(crate) fn run(ids: &[String], yes: bool) -> Result<u8, Fail> {
    let (store, _) = store()?;
    let mut on_terminal = on_terminal;
    let ask: Option<Ask<'_>> = match io::stdin().is_terminal() {
        true => Some(&mut on_terminal),
        false => None,
    };
    let now = jiff::Timestamp::now();
    remove(&store, ids, yes, ask, now, &mut Out::stdout())
}

fn remove(
    store: &SessionStore,
    ids: &[String],
    yes: bool,
    ask: Option<Ask<'_>>,
    now: jiff::Timestamp,
    out: &mut Out<impl io::Write>,
) -> Result<u8, Fail> {
    let mut named = BTreeSet::new();
    let mut found = Vec::new();
    for id in ids {
        let id = store.resolve(id).map_err(fail)?;
        if named.insert(id.clone()) {
            found.push(id);
        }
    }
    let given = Given::default();
    let mut goes = Vec::new();
    let mut refused = false;
    for id in &found {
        match deleting::look(store, id, &given) {
            Ok(deletion) => {
                let why = yes.then(|| unasked(&deletion)).flatten();
                refused |= why.is_some();
                if let Some(why) = why {
                    why.print();
                }
                goes.push(deletion);
            }
            Err(why) => {
                why.print();
                refused = true;
            }
        }
    }
    if refused {
        if found.len() > 1 {
            style::say(style::hint("nothing was deleted; name only the others"));
        }
        return Ok(1);
    }
    if !yes {
        for deletion in &goes {
            for line in shown(deletion, now) {
                out.line(style::stdout(line))?;
            }
        }
        let Some(ask) = ask else {
            return Err(Fail::new(
                "session rm asks before it deletes anything, and nobody is there to ask",
                "pass --yes to delete without a question",
            ));
        };
        let question = match goes.len() {
            1 => "Delete it for good? [y/N] ".to_owned(),
            count => format!("Delete these {count} sessions for good? [y/N] "),
        };
        let answer = ask(&question).map_err(|error| {
            Fail::new(
                format!("the answer could not be read: {error}"),
                "pass --yes to delete without a question",
            )
        })?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            out.line("Nothing was deleted.")?;
            return Ok(1);
        }
    }
    let mut code = 0;
    for deletion in &goes {
        match deleting::delete(store, deletion, &given) {
            Ok(gone) => {
                out.line(style::stdout(format!("Deleted {}.", name(deletion))))?;
                if yes {
                    for stays in stays(deletion) {
                        out.line(style::stdout(stays))?;
                    }
                }
                for kept in &gone.kept {
                    out.line(style::stdout(format!(
                        "Stays: the worktree {}, because a hook blocked its removal: {}",
                        printable(&kept.place),
                        printable(&kept.reason)
                    )))?;
                }
                for fault in gone.faults {
                    style::say(style::literal(format_args!("warning: {fault}")));
                }
                for why in gone.left {
                    style::say(style::literal(format_args!(
                        "warning: not everything is gone yet: {why}; the next servo tries again"
                    )));
                }
            }
            Err(why) => {
                why.print();
                code = 1;
            }
        }
    }
    Ok(code)
}

/// Why a flag cannot agree to `deletion`, which a person has to read about first.
fn unasked(deletion: &Deletion) -> Option<Fail> {
    let id = &deletion.id;
    if deletion.kept {
        return Some(Fail::new(
            format!("you are keeping session {id}, so --yes does not delete it"),
            format!("delete it without --yes, or run servo session keep {id} --off first"),
        ));
    }
    deletion.only_copy.then(|| {
        Fail::new(
            format!("deleting session {id} could lose the only copy of uncommitted work"),
            "delete it without --yes, which asks first",
        )
    })
}

/// What the person reads before they answer.
fn shown(deletion: &Deletion, now: jiff::Timestamp) -> Vec<String> {
    let mut lines = vec![name(deletion)];
    if deletion.kept {
        lines.push("  You are keeping this one.".to_owned());
    }
    if deletion.only_copy {
        lines.push("  The only copy of some uncommitted work may go with it.".to_owned());
    }
    let agents = match deletion.agents {
        0 => String::new(),
        agents => format!("{}, ", counted(agents, "agent")),
    };
    lines.push(format!(
        "  {}, {agents}{}, last used {}. Its cost stays in servo usage.",
        counted(deletion.messages, "message"),
        readable_size(deletion.bytes),
        ago(&deletion.last_used, now)
    ));
    lines.extend(stays(deletion).into_iter().map(|line| format!("  {line}")));
    lines
}

fn stays(deletion: &Deletion) -> Vec<String> {
    let stays = deletion.stays.iter();
    stays
        .map(|stays| {
            let mut what = printable(&stays.what);
            // It follows a colon here.
            if let Some(first) = what.get_mut(..1) {
                first.make_ascii_lowercase();
            }
            match &stays.place {
                Some(place) => format!("Stays: {what}   {}", printable(place)),
                None => format!("Stays: {what}"),
            }
        })
        .collect()
}

fn name(deletion: &Deletion) -> String {
    match &deletion.title {
        Some(title) => format!("\"{}\" ({})", printable(title), deletion.id),
        None => deletion.id.to_string(),
    }
}

fn counted(count: usize, what: &str) -> String {
    match count {
        1 => format!("1 {what}"),
        many => format!("{many} {what}s"),
    }
}

/// How long before `now` it was `at`, in whole days once it is one.
fn ago(at: &str, now: jiff::Timestamp) -> String {
    let Ok(then) = at.parse::<jiff::Timestamp>() else {
        return "at an unknown time".to_owned();
    };
    let minutes = now.duration_since(then).as_secs().max(0) / 60;
    let (count, unit) = match minutes {
        0 => return "just now".to_owned(),
        1..60 => (minutes, "minute"),
        60..1_440 => (minutes / 60, "hour"),
        _ => (minutes / 1_440, "day"),
    };
    let s = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{s} ago")
}

#[cfg(test)]
mod tests;
