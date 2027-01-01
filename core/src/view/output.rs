//! What a block has of the output of a command: all of it, or how it began and ended.

use servo_agent_plugin_sdk::ExecOutcome;
use servo_agent_plugin_sdk::display_safe;
use servo_agent_plugin_sdk::view::CommandOutput;

/// How much of the end of an output a block has, in bytes.
const END_MOST: usize = 16 * 1024;
/// How much of the beginning, when it does not have all.
const START_MOST: usize = 2 * 1024;
/// How long a control sequence can be that came in two pieces.
const SEQUENCE_MOST: usize = 256;

/// The output of a command that ended as `outcome` in the event `seq`. Nothing for one that
/// printed nothing.
pub(super) fn of(outcome: &ExecOutcome, seq: u32) -> Option<CommandOutput> {
    if outcome.output_inline.is_empty() && outcome.output_bytes == 0 {
        return None;
    }
    let mut output = CommandOutput::default();
    let text = display_safe(&outcome.output_inline);
    let (start, end) = around_omission(&text);
    output.more = start.is_some();
    let whole = match start {
        None if end.len() <= END_MOST => true,
        // What was left out is between the two, so each part is cut on its own.
        Some(_) => false,
        None => {
            output.more = true;
            false
        }
    };
    if !whole {
        let start = start.unwrap_or(end);
        let start = &start[..start.floor_char_boundary(START_MOST)];
        output.start = (!start.is_empty()).then(|| start.to_owned());
    }
    output.end = tail(end).to_owned();
    output.bytes = outcome.output_bytes;
    output.lines = Some(outcome.output_lines);
    output.binary = outcome.binary;
    output.saved = outcome.output_path.as_ref().map(|_| u64::from(seq));
    Some(output)
}

/// Add `data` to what a running command printed, and give what of it a person sees.
///
/// `held` is the start of a control sequence whose end has not arrived.
pub(super) fn add(output: &mut CommandOutput, held: &mut String, data: &str) -> String {
    held.push_str(data);
    let cut = unfinished(held).unwrap_or(held.len());
    let rest = held.split_off(cut);
    let seen = display_safe(&std::mem::replace(held, rest)).into_owned();
    output.bytes += data.len() as u64;
    output.end.push_str(&seen);
    // At twice the size, so that a command that prints line after line does not move the
    // whole end for each of them.
    if output.end.len() > 2 * END_MOST {
        if output.start.is_none() {
            let start = output.end.floor_char_boundary(START_MOST);
            output.start = Some(output.end[..start].to_owned());
        }
        output.end = tail(&output.end).to_owned();
        output.more = true;
    }
    seen
}

/// Where a control sequence starts that `text` ends in the middle of.
fn unfinished(text: &str) -> Option<usize> {
    let at = text.rfind('\u{1b}')?;
    let sequence = &text[at + 1..];
    if sequence.len() > SEQUENCE_MOST {
        return None;
    }
    let ended = match sequence.chars().next() {
        None => false,
        Some('[') => sequence[1..].contains(|c: char| ('@'..='~').contains(&c)),
        Some(']' | 'P' | '_' | '^' | 'X') => sequence.contains('\u{7}'),
        Some(_) => true,
    };
    (!ended).then_some(at)
}

/// What stands before and after the line that says what was left out of `text`.
fn around_omission(text: &str) -> (Option<&str>, &str) {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let said = line.trim_end();
        if said.starts_with("[… ") && said.ends_with(']') && said.contains(" bytes omitted") {
            return (Some(&text[..at]), &text[at + line.len()..]);
        }
        at += line.len();
    }
    (None, text)
}

fn tail(text: &str) -> &str {
    let from = text.len().saturating_sub(END_MOST);
    let from = text.ceil_char_boundary(from);
    // From the start of a line, unless that would leave little.
    let line = text[from..].find('\n').filter(|_| from > 0);
    match line {
        Some(line) if line < END_MOST / 2 => &text[from + line + 1..],
        _ => &text[from..],
    }
}

#[cfg(test)]
mod tests;
