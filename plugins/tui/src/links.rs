//! Clickable links, written as OSC 8 around the cells that show them.
//!
//! A reply is laid out as styled spans long before it reaches the screen, and
//! wrapping, tables, quotes and the row caches all carry a span's style and
//! nothing else. So a link travels in its style, as an underline colour that
//! names its target, and [`link`] turns what is left of it in a drawn frame into
//! the escape a terminal reads. The colour never reaches the terminal.

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::ops::Range;
use std::sync::Mutex;

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

/// The longest target made clickable, which is about what terminals take.
const MAX_TARGET: usize = 2048;

/// How many targets one process keeps. A tag has three bytes to name one, and a
/// session that has shown this many links has stopped needing another.
const MAX_TARGETS: usize = 1 << 16;

/// Every target tagged so far, a tag naming one by its place here.
///
/// Process-wide because the rows that hold a tag are cached and outlive the
/// render that made them.
static TARGETS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The tag a span that shows a link to `url` carries, or `None` for a target
/// this surface does not make clickable.
///
/// Only `http`, `https` and `mailto` open something a person expects from a
/// reply; a `file:` or an application's own scheme would hand a model a way to
/// open things on this machine behind a word of its choosing.
pub(crate) fn tag(url: &str) -> Option<Color> {
    let target = target(url)?;
    let mut targets = TARGETS.lock().unwrap_or_else(|poison| poison.into_inner());
    let at = match targets.iter().position(|known| *known == target) {
        Some(at) => at,
        None => {
            if targets.len() >= MAX_TARGETS {
                return None;
            }
            targets.push(target);
            targets.len() - 1
        }
    };
    let [_, red, green, blue] = u32::try_from(at + 1).ok()?.to_be_bytes();
    Some(Color::Rgb(red, green, blue))
}

/// What marks the tag of a [`number`]. It is over every tag of an address.
const NUMBERED: u32 = 1 << 23;

/// The tag of the number of a pull request. The frame knows which one that is, how it stands,
/// and where it leads, which changes while the row that shows it is kept.
pub(crate) fn number(number: u32) -> Option<Color> {
    let numbered = (number < NUMBERED).then_some(NUMBERED | number)?;
    let [_, red, green, blue] = numbered.to_be_bytes();
    Some(Color::Rgb(red, green, blue))
}

/// `url` as it may be written inside the escape: every byte a terminal could act
/// on, and every one outside printable ASCII, percent-encoded.
fn target(url: &str) -> Option<String> {
    let clickable = ["http://", "https://", "mailto:"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    });
    if !clickable || url.len() > MAX_TARGET {
        return None;
    }
    let mut target = String::with_capacity(url.len());
    for byte in url.bytes() {
        match byte.is_ascii_graphic() {
            true => target.push(char::from(byte)),
            false => target.push_str(&format!("%{byte:02X}")),
        }
    }
    Some(target)
}

/// Where the bare `http` and `https` addresses in `text` are.
///
/// An address runs to the first character that ends one in prose: a space, a
/// quote, an angle bracket, or anything outside ASCII that is no letter or
/// digit. The punctuation of the sentence around it is left out, and so is a
/// closing bracket that it does not open itself. One that continues a longer
/// scheme, such as `git+https:`, is not a web address.
pub(crate) fn addresses(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find("://") {
        let host = from + at + "://".len();
        let before = &text[from..from + at];
        from = host;
        let scheme = before
            .rfind(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
            .map_or(before, |last| &before[last..])
            .trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        if !["http", "https"]
            .iter()
            .any(|web| scheme.eq_ignore_ascii_case(web))
            || !text[host..].starts_with(char::is_alphanumeric)
        {
            continue;
        }
        let end = text[host..]
            .find(ends_an_address)
            .map_or(text.len(), |length| host + length);
        let end = host + without_punctuation(&text[host..end]).len();
        found.push(host - "://".len() - scheme.len()..end);
        from = end;
    }
    found
}

fn ends_an_address(c: char) -> bool {
    match c.is_ascii() {
        true => !c.is_ascii_graphic() || matches!(c, '<' | '>' | '"' | '`'),
        false => !c.is_alphanumeric(),
    }
}

/// `address` without the punctuation after it that belongs to the sentence.
fn without_punctuation(mut address: &str) -> &str {
    while let Some(last) = address.chars().next_back() {
        let opening = match last {
            '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' => None,
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            _ => break,
        };
        if let Some(opening) = opening
            && address.matches(opening).count() >= address.matches(last).count()
        {
            break;
        }
        address = &address[..address.len() - last.len_utf8()];
    }
    address
}

/// The number and the target of the link that `tag` names, for text that goes to a stream
/// rather than to a frame.
pub(crate) fn target_of(tag: Option<Color>) -> Option<(u32, String)> {
    let Color::Rgb(red, green, blue) = tag? else {
        return None;
    };
    let id = u32::from_be_bytes([0, red, green, blue]);
    let targets = TARGETS.lock().unwrap_or_else(|poison| poison.into_inner());
    let target = targets.get((id as usize).checked_sub(1)?)?;
    Some((id, target.clone()))
}

/// Turn every tag left in a drawn frame into a link around its cell.
///
/// Each cell opens and closes its own link, because only the cells that changed
/// are written: a link opened on one and closed on another would spill over
/// whatever stood between them. The shared `id` is what makes a terminal treat
/// the cells, over as many rows as they wrap, as one link.
///
/// `numbers` has the pull requests that are known, for the tags of a [`number`].
pub(crate) fn link(buffer: &mut Buffer, numbers: impl FnOnce() -> HashMap<u32, (Style, String)>) {
    let mut ask = Some(numbers);
    let mut known = HashMap::new();
    let targets = TARGETS.lock().unwrap_or_else(|poison| poison.into_inner());
    for cell in &mut buffer.content {
        let Color::Rgb(red, green, blue) = cell.underline_color else {
            continue;
        };
        cell.underline_color = Color::Reset;
        let id = u32::from_be_bytes([0, red, green, blue]);
        let numbered = id & NUMBERED != 0;
        if numbered && let Some(ask) = ask.take() {
            for (number, (style, url)) in ask() {
                known.extend(target(&url).map(|target| (number, (style, target))));
            }
        }
        let target = match numbered {
            true => known.get(&(id & !NUMBERED)).map(|(style, target)| {
                let style = style.add_modifier(Modifier::UNDERLINED);
                cell.set_style(style);
                target
            }),
            false => (id as usize).checked_sub(1).and_then(|at| targets.get(at)),
        };
        let Some(target) = target else {
            continue;
        };
        let width = u16::try_from(cell.symbol().width()).ok();
        let Some(width) = width.and_then(NonZeroU16::new) else {
            continue;
        };
        let linked = format!(
            "\u{1b}]8;id={id};{target}\u{1b}\\{}\u{1b}]8;;\u{1b}\\",
            cell.symbol()
        );
        cell.set_symbol(&linked)
            .set_diff_option(CellDiffOption::ForcedWidth(width));
    }
}

#[cfg(test)]
mod tests;
