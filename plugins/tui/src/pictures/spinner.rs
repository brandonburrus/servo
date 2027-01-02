//! The running mark: three dots, each a little after the one before it.
//!
//! In kitty and Ghostty they are an image, the Mac app's dots, which bob and brighten. Any
//! other terminal gets three dots of text that brighten in place, and where there is one cell
//! for a mark, a small `⋯` that does.
//!
//! The view only draws characters that stand for a mark ([`MARK`], [`DOTS`], [`SMALL`]).
//! Just before the frame is written, [`turn`] puts this moment's dots in their place. So
//! nothing that draws a spinner counts frames or builds a row again for one.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _};
use ratatui::buffer::{Buffer, Cell as Drawn};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use servo_agent_plugin_sdk::Rgb;

use super::{CHUNK, Cell, MARKS, PLACE, Store, deletes};
use crate::list::cells;
use crate::view::fade;

/// What stands for the image until the frame is written. Like the others it is from a
/// private use area, so it is one cell wide and nobody's text holds it.
#[cfg(not(test))]
pub(crate) const MARK: &str = "\u{f5ee0}";
/// One that can be read in a snapshot.
#[cfg(test)]
pub(crate) const MARK: &str = "∴";

/// What stands for the three dots of text.
pub(crate) const DOTS: &str = "\u{f5ee1}\u{f5ee2}\u{f5ee3}";

/// What stands for the dots of text where a mark has one cell.
pub(crate) const SMALL: &str = "\u{f5ee4}";

/// What is drawn for a dot of [`DOTS`], and for [`SMALL`].
const DOT: char = '•';
const ROW: char = '⋯';

/// The frames of one round: one for each of the surface's 33ms ticks, 1.1s in all.
const FRAMES: u32 = 33;
const FRAME_MS: u128 = 33;

/// The first number of a spinner's images, far above what sent pictures count up to.
const FIRST: u32 = 0x005e_0000;

/// When a dot is at its highest and when it is back, and how long after the one before it
/// each dot goes, as parts of a round.
const UP: f64 = 0.25;
const DOWN: f64 = 0.55;
const LATER: f64 = 0.14 / 1.1;

/// A dot's radius, the way from one to the next, and how far one rises, in cell widths.
const RADIUS: f64 = 0.2;
const APART: f64 = 0.6;
const RISE: f64 = 0.4;

/// How much of its color a dot has at rest: in the image, and as text, where nothing but
/// that changes.
const REST: f64 = 0.45;
const REST_OF_TEXT: f64 = 0.35;

static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Which cells an image has. The dots are in the middle of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Seat {
    /// The mark's and the blanks on both sides, so that they are centred where the settled
    /// dot is.
    Both,
    /// The mark's and one blank beside it, where the dots stand closer together.
    One,
}

impl Seat {
    fn cells(self) -> u32 {
        match self {
            Self::Both => 3,
            Self::One => 2,
        }
    }
}

/// The frames made so far, by colour, size of cell and seat, and which the terminal has.
/// A font size that changes leaves the old frames with the terminal until it is given
/// back: they are a few kilobytes each.
#[derive(Default)]
pub(super) struct Spins {
    first: HashMap<([u8; 3], Cell, Seat), u32>,
    sent: HashSet<u32>,
}

impl Spins {
    pub(super) fn forget(&mut self) {
        self.sent.clear();
    }

    /// What frees the frames the terminal has.
    pub(super) fn deletes(&self) -> String {
        let ids = self.sent.iter().flat_map(|first| *first..*first + FRAMES);
        ids.map(deletes).collect()
    }
}

/// Whether the colors are 24-bit ones, which the image needs: its number is one.
#[cfg(not(test))]
static COLORED: AtomicBool = AtomicBool::new(true);

/// Say whether what is drawn next has 24-bit colors. Rows that were laid out before are laid
/// out again when that changes, as they are with each new palette.
#[cfg(not(test))]
pub(crate) fn colored(is: bool) {
    COLORED.store(is, Ordering::Relaxed);
}

/// Whether the terminal gets the image rather than dots of text. The gutter goes by it.
#[cfg(not(test))]
pub(crate) fn shown() -> bool {
    super::capable() && COLORED.load(Ordering::Relaxed)
}

/// The layout of tests is the one with the image, unless one asks for [`as_text`].
#[cfg(test)]
pub(crate) fn shown() -> bool {
    !AS_TEXT.get()
}

#[cfg(test)]
thread_local! {
    static AS_TEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Lay out as in a terminal that shows no images, for the rest of this test.
#[cfg(test)]
pub(crate) fn as_text() {
    AS_TEXT.set(true);
}

/// Put the dots of this moment in every mark of `buffer`, over a page in the colour `page`.
/// The answer is what the terminal has to be sent first, and whether a mark is on screen,
/// which is when the surface has to draw again at the next tick.
pub(crate) fn turn(buffer: &mut Buffer, page: Option<Rgb>) -> (String, bool) {
    if !buffer.content.iter().any(|cell| stands(cell).is_some()) {
        return (String::new(), false);
    }
    let sends = place(&mut super::store(), buffer, super::cell(), now(), page);
    (sends, true)
}

fn now() -> u32 {
    (BEGAN.elapsed().as_millis() / FRAME_MS % u128::from(FRAMES)) as u32
}

/// The character of a mark that `cell` holds.
fn stands(cell: &Drawn) -> Option<char> {
    cell.symbol().chars().next().filter(|ch| is_mark(*ch))
}

fn is_mark(ch: char) -> bool {
    [MARK, DOTS, SMALL].iter().any(|mark| mark.contains(ch))
}

fn place(
    store: &mut Store,
    buffer: &mut Buffer,
    cell: Option<Cell>,
    frame: u32,
    page: Option<Rgb>,
) -> String {
    let mut sends = String::new();
    let width = usize::from(buffer.area.width).max(1);
    for at in 0..buffer.content.len() {
        let Some(mark) = stands(&buffer.content[at]) else {
            continue;
        };
        let blank = |at: usize| buffer.content.get(at).is_some_and(|it| it.symbol() == " ");
        // The second cell of a wide character reads as a blank.
        let wide = at % width > 1 && cells(buffer.content[at - 2].symbol()) > 1;
        let before = at % width != 0 && blank(at - 1) && !wide;
        let after = (at + 1) % width != 0 && blank(at + 1);
        let seat = match (before, after) {
            _ if !MARK.contains(mark) => None,
            (true, true) => Some((at - 1, Seat::Both)),
            (false, true) => Some((at, Seat::One)),
            (true, false) => Some((at - 1, Seat::One)),
            (false, false) => None,
        };
        let image = match (seat, cell, buffer.content[at].fg) {
            (Some((from, seat)), Some(cell), Color::Rgb(red, green, blue)) => {
                sent(store, [red, green, blue], cell, seat, &mut sends)
                    .map(|first| (from, seat, first))
            }
            _ => None,
        };
        let Some((from, seat, first)) = image else {
            let (shape, strength) = text(mark, frame);
            let drawn = &mut buffer.content[at];
            drawn.set_char(shape);
            match (drawn.fg, page) {
                (Color::Rgb(..), Some(page)) => fade::fade(drawn, strength as f32, page),
                _ => drawn.modifier.set(Modifier::DIM, is_low(strength)),
            }
            continue;
        };
        let [_, red, green, blue] = (first + frame).to_be_bytes();
        let taken = &mut buffer.content[from..from + seat.cells() as usize];
        for (column, drawn) in taken.iter_mut().enumerate() {
            drawn.set_symbol(&String::from_iter([PLACE, MARKS[0], MARKS[column]]));
            drawn.fg = Color::Rgb(red, green, blue);
            // It would name a placement of the image.
            drawn.underline_color = Color::Reset;
        }
    }
    sends
}

/// The marks of `row` as this moment's dots of text, for rows that no buffer holds.
pub(crate) fn lit(row: &mut Line<'static>, page: Option<Rgb>) {
    if row.spans.iter().any(|span| span.content.contains(is_mark)) {
        light(row, now(), page);
    }
}

/// Have the marks of `row` stand still, as in rows that are kept from work that is over.
pub(crate) fn still(row: &mut Line<'static>) {
    for span in &mut row.spans {
        if span.content.contains(is_mark) {
            let stands = |mark: char| match is_mark(mark) {
                true => text(mark, 0).0,
                false => mark,
            };
            span.content = span.content.chars().map(stands).collect::<String>().into();
        }
    }
}

fn light(row: &mut Line<'static>, frame: u32, page: Option<Rgb>) {
    let spans = std::mem::take(&mut row.spans);
    row.spans = spans
        .into_iter()
        .flat_map(|span| match span.content.contains(is_mark) {
            false => vec![span],
            true => {
                let dots = span.content.chars().map(|mark| {
                    if !is_mark(mark) {
                        return Span::styled(mark.to_string(), span.style);
                    }
                    let (shape, strength) = text(mark, frame);
                    Span::styled(shape.to_string(), lighter(span.style, strength, page))
                });
                dots.collect()
            }
        })
        .collect();
}

fn lighter(style: Style, strength: f64, page: Option<Rgb>) -> Style {
    match (style.fg, page) {
        (Some(Color::Rgb(red, green, blue)), Some(page)) => {
            style.fg(fade::mixed((red, green, blue), page, strength as f32))
        }
        _ if is_low(strength) => style.add_modifier(Modifier::DIM),
        _ => style.remove_modifier(Modifier::DIM),
    }
}

/// Whether a dot is the darker of the two that a terminal without 24-bit color has.
fn is_low(strength: f64) -> bool {
    strength < (1.0 + REST_OF_TEXT) / 2.0
}

/// What is drawn for `mark` as text, and how much of its color it has.
fn text(mark: char, frame: u32) -> (char, f64) {
    let strength = |dot| REST_OF_TEXT + (1.0 - REST_OF_TEXT) * risen(frame, dot);
    match DOTS.chars().position(|it| it == mark) {
        Some(dot) => (DOT, strength(dot as u32)),
        None => (ROW, strength(1)),
    }
}

/// How far up dot `dot` is in `frame`, from 0 to 1.
fn risen(frame: u32, dot: u32) -> f64 {
    let at = (f64::from(frame) / f64::from(FRAMES) - LATER * f64::from(dot)).rem_euclid(1.0);
    let eased = |part: f64| part * part * (3.0 - 2.0 * part);
    if at < UP {
        eased(at / UP)
    } else if at < DOWN {
        1.0 - eased((at - UP) / (DOWN - UP))
    } else {
        0.0
    }
}

/// The number of the first frame in `color`, once the terminal has them all or is about
/// to with `sends`. `None` while a picture is half sent: nothing may come between its
/// parts.
fn sent(
    store: &mut Store,
    color: [u8; 3],
    cell: Cell,
    seat: Seat,
    sends: &mut String,
) -> Option<u32> {
    let next = FIRST + store.spins.first.len() as u32 * FRAMES;
    let first = *store.spins.first.entry((color, cell, seat)).or_insert(next);
    if store.spins.sent.contains(&first) {
        return Some(first);
    }
    if store.sending.is_some() {
        return None;
    }
    for frame in 0..FRAMES {
        let data = STANDARD.encode(drawn(color, cell, seat, frame)?);
        let id = first + frame;
        let columns = seat.cells();
        for (part, chunk) in data.as_bytes().chunks(CHUNK).enumerate() {
            let more = u8::from((part + 1) * CHUNK < data.len());
            sends.push_str("\x1b_Gq=2,");
            if part == 0 {
                sends.push_str(&format!("a=T,U=1,f=100,i={id},c={columns},r=1,"));
            }
            // Base64 is ASCII.
            let chunk = std::str::from_utf8(chunk).ok()?;
            sends.push_str(&format!("m={more};{chunk}\x1b\\"));
        }
    }
    store.spins.sent.insert(first);
    Some(first)
}

/// Frame `frame` as a PNG that fills the cells of `seat`: the dots over nothing.
fn drawn(color: [u8; 3], cell: Cell, seat: Seat, frame: u32) -> Option<Vec<u8>> {
    let (width, height) = (u32::from(cell.width) * seat.cells(), u32::from(cell.height));
    let one = f64::from(cell.width);
    let radius = (one * RADIUS).max(1.0);
    let apart = match seat {
        Seat::Both => one * APART,
        // What two cells have room for, with a little left beside the words.
        Seat::One => one * APART * 0.85,
    };
    let rest = f64::from(height) / 2.0 + one * RISE / 4.0;
    let dots = [0, 1, 2].map(|dot| {
        let risen = risen(frame, dot);
        let x = f64::from(width) / 2.0 + (f64::from(dot) - 1.0) * apart;
        (x, rest - one * RISE * risen, REST + (1.0 - REST) * risen)
    });
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let (px, py) = (f64::from(column) + 0.5, f64::from(row) + 0.5);
            let cover = dots.iter().map(|(x, y, strength)| {
                strength * (radius + 0.5 - (px - x).hypot(py - y)).clamp(0.0, 1.0)
            });
            pixels.extend_from_slice(&color);
            pixels.push((cover.fold(0.0, f64::max) * 255.0).round() as u8);
        }
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&pixels, width, height, ExtendedColorType::Rgba8)
        .ok()?;
    Some(png)
}

#[cfg(test)]
mod tests;
