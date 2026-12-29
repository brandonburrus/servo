//! What the owner and the model read about a goal.

use servo_agent_sdk::display_safe;

use crate::goal::Goal;

/// `text` on one line that draws as itself, with at most `most` characters.
pub(crate) fn line(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = display_safe(&words.join(" ")).trim().to_owned();
    if line.chars().count() <= most {
        return line;
    }
    line.chars().take(most - 1).chain(['…']).collect()
}

/// The last `most` bytes of `text`, from the start of a character.
pub(crate) fn tail(text: &str, most: usize) -> &str {
    let mut from = text.len().saturating_sub(most);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    &text[from..]
}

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

/// What the model reads when a turn ended too early. How to end the goal is in it only when
/// the model was not told yet.
pub(crate) fn push(goal: &Goal) -> String {
    let missing = match goal.missing.as_str() {
        "" => String::new(),
        missing => format!("Still missing: {missing}\n"),
    };
    let ways = match goal.explained {
        true => " `goal done`, `goal blocked` and `wake --in` work as before.".to_owned(),
        false => format!("\n{}", ways(goal)),
    };
    format!(
        "Your turn ended, and the goal that the user set is still open:\n\n{}\n\n{missing}Go on \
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
