//! What is different in two texts.

use servo_agent_plugin_sdk::protocol::QuestionLine;

/// How many lines that are the same are said beside a change.
const AROUND: usize = 1;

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

fn note(text: impl Into<String>) -> QuestionLine {
    QuestionLine::Note { text: text.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changed_has_a_line_around_it() {
        let said: Vec<String> = changes("a\nb\nc\nd\ne\nf", "a\nb\nC\nd\ne\nf\ng")
            .into_iter()
            .map(|line| match line {
                QuestionLine::Added { text } => format!("+{text}"),
                QuestionLine::Removed { text } => format!("-{text}"),
                QuestionLine::Note { text } => text,
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(said, ["  b", "-c", "+C", "  d", "…", "  f", "+g"]);
        assert_eq!(changes("a", "a"), []);
        assert_eq!(changes("", "a").len(), 1);
    }
}
