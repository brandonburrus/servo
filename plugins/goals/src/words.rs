//! What the owner and the model read about a goal.

pub(crate) use servo_agent_plugin_sdk::end_of as tail;
pub(crate) use servo_agent_plugin_sdk::helpers::words::line;

use crate::goal::Goal;

pub(crate) fn dollars(micros: u64) -> String {
    format!("${:.2}", micros as f64 / 1_000_000.0)
}

/// `1 turn`, `4 turns`.
pub(crate) fn turns(count: u32) -> String {
    match count {
        1 => "1 turn".to_owned(),
        count => format!("{count} turns"),
    }
}

/// A time as its two largest units: `40s`, `12m`, `2h 5m`.
pub(crate) fn time(ms: u64) -> String {
    let seconds = ms / 1000;
    match (seconds / 3600, seconds / 60 % 60) {
        (0, 0) => format!("{seconds}s"),
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

/// How far the goal goes: `at most $5.00 or 50 turns`.
pub(crate) fn at_most(goal: &Goal) -> String {
    match goal.priced {
        true => format!(
            "at most {} or {}",
            dollars(goal.most_cost),
            turns(goal.most_turns)
        ),
        false => format!("at most {}", turns(goal.most_turns)),
    }
}

/// What the commands do, for the end of what the model reads.
fn ways(goal: &Goal) -> String {
    let check = match &goal.check {
        Some(check) => format!(
            "Servo then runs the user's check, `{}`, and a second model compares",
            line(check, 200)
        ),
        None => "A second model then compares".to_owned(),
    };
    format!(
        "- When all of it is true, run `goal done \"<how you know>\"`. {check} what you say with \
         the commands that were run and the files that changed, so run what proves it here first, and not only in an agent.\n\
         - If only the user can decide something, or if it can't be met, run \
         `goal blocked \"<your question>\"`.\n\
         - To wait for something outside this computer, run `wake --in 10m` and end your turn. \
         Waiting for jobs and agents works as always.\n\
         If you end a turn without any of these, Servo starts another one."
    )
}

/// What the model reads with the message that sets the goal.
pub(crate) fn brief(goal: &Goal) -> String {
    format!(
        "The user's message above is a goal for this session. Keep working until all of it is \
         true.\n{}",
        ways(goal)
    )
}

/// What it reads with the answer that has it carry out a plan, of which `says` tells.
pub(crate) fn of_plan(goal: &Goal, says: &str) -> String {
    format!("{says}\n{}", ways(goal))
}

/// What the model reads when a turn ended too early. How to end the goal is in it only when
/// the model was not told yet. `next` is the task of its plan that comes next.
pub(crate) fn push(goal: &Goal, next: Option<&str>) -> String {
    let next = next.map_or_else(String::new, |next| format!("{next}\n"));
    let missing = match goal.missing.as_str() {
        "" => String::new(),
        missing => format!("Still missing: {missing}\n"),
    };
    let ways = match goal.explained {
        true => " `goal done`, `goal blocked` and `wake --in` work as before.".to_owned(),
        false => format!("\n{}", ways(goal)),
    };
    format!(
        "Your turn ended, and the goal that the user set is still open:\n\n{}\n\n{missing}{next}Go on \
         with it.{ways}",
        goal.text
    )
}

/// What the model reads with a message of the owner while there is a goal.
pub(crate) fn reminder(goal: &Goal) -> String {
    format!(
        "This session has a goal, which stays open: {}\nThe user's message comes first. `goal \
         show` says how the goal stands.",
        line(&goal.text, 400)
    )
}

#[cfg(test)]
mod tests;
