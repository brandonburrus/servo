//! The running mark as an image, in kitty and Ghostty: an arc that turns smoothly.
//!
//! The view draws it as [`MARK`] with a blank cell after it, wherever it would draw a
//! wedge. Just before the frame is written, [`turn`] puts the image on those two cells.
//! So nothing that draws a spinner knows which kind the terminal gets, and one that
//! cannot show the image here gets a wedge.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _};
use ratatui::buffer::{Buffer, Cell as Drawn};
use ratatui::style::Color;

use super::{CAPABLE, CHUNK, Cell, MARKS, Ordering, PLACE, Store, deletes};

/// What stands for the image until the frame is written. From a private use area, so it
/// is one cell wide and nobody's text holds it.
pub(crate) const MARK: char = '\u{f5ee0}';

/// The frames of one turn: one for each of the surface's 33ms ticks, about 0.7s in all.
const FRAMES: u32 = 21;
const FRAME_MS: u128 = 33;

/// The first number of a spinner's images, far above what sent pictures count up to.
const FIRST: u32 = 0x005e_0000;

/// The arc, in degrees, and its sizes in cell widths: across, about that of the settled
/// dot it comes to rest as, and the line's thickness.
const SWEEP: f64 = 120.0;
const ACROSS: f64 = 1.05;
const LINE: f64 = 0.225;

/// The wedges drawn where the image cannot be.
pub(crate) const WEDGES: [char; 4] = ['◜', '◝', '◞', '◟'];

static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The frames made so far, by colour and size of cell, and which the terminal has.
/// A font size that changes leaves the old frames with the terminal until it is given
/// back: they are a few kilobytes each.
#[derive(Default)]
pub(super) struct Spins {
    first: HashMap<([u8; 3], Cell), u32>,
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

/// Whether the view should draw [`MARK`] rather than a wedge.
pub(crate) fn shown() -> bool {
    CAPABLE.load(Ordering::Relaxed) && crate::terminal::enhanced_keys()
}

/// Put the frame of this moment on every [`MARK`] of `buffer`. The answer is what the
/// terminal has to be sent first, and whether an image is on screen, which is when the
/// surface has to draw again at the next tick.
pub(crate) fn turn(buffer: &mut Buffer) -> (String, bool) {
    if !buffer.content.iter().any(is_mark) {
        return (String::new(), false);
    }
    let frame = (BEGAN.elapsed().as_millis() / FRAME_MS % u128::from(FRAMES)) as u32;
    place(&mut super::store(), buffer, super::cell(), frame)
}

fn is_mark(cell: &Drawn) -> bool {
    cell.symbol().starts_with(MARK)
}

fn place(store: &mut Store, buffer: &mut Buffer, cell: Option<Cell>, frame: u32) -> (String, bool) {
    let mut sends = String::new();
    let mut turning = false;
    let width = usize::from(buffer.area.width).max(1);
    for at in 0..buffer.content.len() {
        if !is_mark(&buffer.content[at]) {
            continue;
        }
        // The image takes the blank after the mark too, on the same row.
        let room = (at + 1) % width != 0
            && buffer
                .content
                .get(at + 1)
                .is_some_and(|next| next.symbol() == " ");
        let first = match (cell, buffer.content[at].fg) {
            (Some(cell), Color::Rgb(red, green, blue)) if room => {
                sent(store, [red, green, blue], cell, &mut sends)
            }
            _ => None,
        };
        let Some(first) = first else {
            let wedge = WEDGES[(frame * WEDGES.len() as u32 / FRAMES) as usize % WEDGES.len()];
            buffer.content[at].set_char(wedge);
            continue;
        };
        let [_, red, green, blue] = (first + frame).to_be_bytes();
        for (column, drawn) in buffer.content[at..at + 2].iter_mut().enumerate() {
            drawn.set_symbol(&String::from_iter([PLACE, MARKS[0], MARKS[column]]));
            drawn.fg = Color::Rgb(red, green, blue);
            // It would name a placement of the image.
            drawn.underline_color = Color::Reset;
        }
        turning = true;
    }
    (sends, turning)
}

/// The number of the first frame in `color`, once the terminal has them all or is about
/// to with `sends`. `None` while a picture is half sent: nothing may come between its
/// parts.
fn sent(store: &mut Store, color: [u8; 3], cell: Cell, sends: &mut String) -> Option<u32> {
    let next = FIRST + store.spins.first.len() as u32 * FRAMES;
    let first = *store.spins.first.entry((color, cell)).or_insert(next);
    if store.spins.sent.contains(&first) {
        return Some(first);
    }
    if store.sending.is_some() {
        return None;
    }
    for frame in 0..FRAMES {
        let data = STANDARD.encode(drawn(color, cell, frame)?);
        let id = first + frame;
        for (part, chunk) in data.as_bytes().chunks(CHUNK).enumerate() {
            let more = u8::from((part + 1) * CHUNK < data.len());
            sends.push_str("\x1b_Gq=2,");
            if part == 0 {
                sends.push_str(&format!("a=T,U=1,f=100,i={id},c=2,r=1,"));
            }
            // Base64 is ASCII.
            let chunk = std::str::from_utf8(chunk).ok()?;
            sends.push_str(&format!("m={more};{chunk}\x1b\\"));
        }
    }
    store.spins.sent.insert(first);
    Some(first)
}

/// Frame `frame` as a PNG that fills two cells: the arc centred on the first of them,
/// where the settled dot is, over nothing.
fn drawn(color: [u8; 3], cell: Cell, frame: u32) -> Option<Vec<u8>> {
    let (width, height) = (u32::from(cell.width) * 2, u32::from(cell.height));
    let one = f64::from(cell.width);
    let line = (one * LINE).max(1.4);
    let radius = (one * ACROSS - line) / 2.0;
    // Moved right of the cell's middle only when it would be cut off there.
    let x = (one / 2.0).max(radius + line / 2.0 + 0.5);
    let y = f64::from(height) / 2.0;
    let start = f64::from(frame) * 360.0 / f64::from(FRAMES) - 180.0;
    let end = |degrees: f64| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        (x + radius * cos, y + radius * sin)
    };
    let ends = [end(start), end(start + SWEEP)];
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let (px, py) = (f64::from(column) + 0.5, f64::from(row) + 0.5);
            let turned = ((py - y).atan2(px - x).to_degrees() - start).rem_euclid(360.0);
            let from = if turned <= SWEEP {
                ((px - x).hypot(py - y) - radius).abs()
            } else {
                let far = |(ex, ey): (f64, f64)| (px - ex).hypot(py - ey);
                far(ends[0]).min(far(ends[1]))
            };
            let cover = (line / 2.0 + 0.5 - from).clamp(0.0, 1.0);
            pixels.extend_from_slice(&color);
            pixels.push((cover * 255.0).round() as u8);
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
