//! What a sequence diagram says that its grammar reads as something else.
//!
//! The words of the language count in any case, so `Servo->>Opt: start` does not parse,
//! and a text ends at its first `#` or `;`. Here the first letter of such a name, and
//! each such mark, goes in as a private-use letter, which means nothing to the grammar,
//! and comes back out of the drawing as it was.

use super::Piece;

/// The words that the grammar reads at the start of a name.
const WORDS: [&str; 30] = [
    "accdescr",
    "acctitle",
    "activate",
    "actor",
    "alt",
    "and",
    "autonumber",
    "box",
    "break",
    "create",
    "critical",
    "deactivate",
    "destroy",
    "details",
    "else",
    "end",
    "link",
    "links",
    "loop",
    "note",
    "off",
    "opt",
    "option",
    "over",
    "par",
    "par_over",
    "participant",
    "properties",
    "rect",
    "title",
];

/// The arrows of messages, a longer one before the ones that it starts with.
const ARROWS: [&str; 10] = [
    "<<-->>", "<<->>", "-->>", "->>", "-->", "->", "--x", "-x", "--)", "-)",
];

/// Where the letters begin that stand for the ones of ASCII. No font has icons there.
const FIRST: u32 = 0x10_F000;

/// `source` with what its grammar would misread put out of its way. `None` when there is
/// nothing like that, or it is another kind.
pub(super) fn guarded(source: &str) -> Option<String> {
    if super::read::Source::read(source)?.kind != "sequenceDiagram" {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    let mut any = false;
    for line in source.lines() {
        let mut done = 0;
        let names = names(line).into_iter().filter(|at| is_word(&line[*at..]));
        for at in names.chain(marks(line)) {
            out.push_str(&line[done..at]);
            out.extend(line[at..].chars().next().and_then(hidden));
            done = at + 1;
            any = true;
        }
        out.push_str(&line[done..]);
        out.push('\n');
    }
    any.then_some(out)
}

/// Put the letters back that [`guarded`] took out.
pub(super) fn restore(rows: &mut [Vec<Piece>]) {
    for piece in rows.iter_mut().flatten() {
        let letter = |glyph: char| {
            let shown = u32::from(glyph).checked_sub(FIRST).and_then(char::from_u32);
            shown.filter(char::is_ascii_graphic).unwrap_or(glyph)
        };
        if piece.text.contains(|glyph| letter(glyph) != glyph) {
            piece.text = piece.text.chars().map(letter).collect();
        }
    }
}

/// The letter that stands for one of ASCII.
fn hidden(glyph: char) -> Option<char> {
    char::from_u32(FIRST + u32::from(glyph))
}

/// Whether `text` starts with a word of the language.
fn is_word(text: &str) -> bool {
    let end = text
        .find(|glyph: char| !(glyph.is_ascii_alphanumeric() || glyph == '_'))
        .unwrap_or(text.len());
    WORDS.contains(&text[..end].to_ascii_lowercase().as_str())
}

/// Where the first of [`ARROWS`] in `line` starts and ends.
fn arrow(line: &str) -> Option<(usize, usize)> {
    line.char_indices().find_map(|(at, _)| {
        let arrow = ARROWS
            .iter()
            .find(|arrow| line[at..].starts_with(**arrow))?;
        Some((at, at + arrow.len()))
    })
}

/// What a line of a sequence diagram opens or divides a frame with, and the title that
/// follows it.
pub(super) fn frame(line: &str) -> Option<(usize, &str)> {
    const FRAMES: [&str; 9] = [
        "alt", "and", "break", "critical", "else", "loop", "opt", "option", "par",
    ];
    let from = super::read::indent(line);
    let end = from + line[from..].find(char::is_whitespace)?;
    let title = line[end..].trim_start();
    let opens = FRAMES
        .iter()
        .any(|word| line[from..end].eq_ignore_ascii_case(word));
    (opens && !title.is_empty()).then(|| (line.len() - title.len(), title.trim_end()))
}

/// Where the text of a message, a note, or a frame has a mark that would end it.
fn marks(line: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let (from, text) = match (frame(line), line.split_once(':')) {
        (Some(title), _) => title,
        (None, Some((before, text))) => {
            let noted = super::read::word(before).0.eq_ignore_ascii_case("note");
            let said = noted || arrow(before).is_some();
            if !said || before.trim_start().starts_with("%%") {
                return found;
            }
            (before.len() + 1, text)
        }
        (None, None) => return found,
    };
    // `A->>B: one; B->>A: two` is two messages.
    if arrow(text).is_some() {
        return found;
    }
    let text = text.trim_end();
    let mut entity = 0;
    for (at, mark) in text.match_indices(['#', ';']) {
        if at < entity {
            continue;
        }
        // `#quot;` and `#35;` are characters. `#12;` is none that shows.
        let name = text[at + 1..].split_once(';').map_or("", |(name, _)| name);
        let named = !name.is_empty()
            && name.chars().all(|glyph| glyph.is_ascii_alphanumeric())
            && name.parse::<u32>().map_or(true, |code| code >= 32);
        if mark == "#" && named {
            entity = at + name.len() + 2;
        } else if mark == "#" || at + 1 < text.len() {
            // A `;` at the end is one of the grammar's.
            found.push(from + at);
        }
    }
    found
}

/// Where the names of participants start in `line`.
fn names(line: &str) -> Vec<usize> {
    let start = |at: usize| line.len() - line[at..].trim_start().len();
    let mut first = start(0);
    if line[first..].starts_with("%%") {
        return Vec::new();
    }
    let said = line.find(':').unwrap_or(line.len());
    if let Some((from, to)) = arrow(&line[..said]) {
        let sender = line[first..from].trim();
        // `loop until A` opens a block, and only a whole word is a name.
        let mut found = Vec::new();
        if !sender.contains(char::is_whitespace) {
            found.push(first);
        }
        let receiver = start(to);
        let sign = line[receiver..].starts_with(['+', '-']);
        found.push(if sign { start(receiver + 1) } else { receiver });
        return found;
    }
    let mut word = |words: &[&str]| {
        let rest = &line[first..];
        let end = rest.find(char::is_whitespace)?;
        let found = words
            .iter()
            .any(|word| rest[..end].eq_ignore_ascii_case(word));
        found.then(|| first = start(first + end))
    };
    let _ = word(&["create"]);
    if word(&["participant", "actor", "activate", "deactivate", "destroy"]).is_some() {
        return vec![first];
    }
    if word(&["note"]).is_none() {
        return Vec::new();
    }
    let _ = word(&["left", "right"]);
    if word(&["over", "of"]).is_none() {
        return Vec::new();
    }
    let listed = first..said.max(first);
    std::iter::once(first)
        .chain(
            line[listed]
                .match_indices(',')
                .map(|(at, _)| start(first + at + 1)),
        )
        .collect()
}
