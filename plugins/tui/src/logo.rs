//! The Servo mark behind an empty conversation, in braille dots.
//!
//! The mark is a flat shape with a little depth. It sways about its upright axis, which
//! shows the depth on one edge and then the other, and turns in its own plane meanwhile.
//! Each dot of a cell looks along its own line of sight: one that meets the face of the
//! mark is set, and one that meets only the depth behind the face is set on every other
//! dot, so the side reads as the darker of the two.
//!
//! The pose is a function of the surface's tick count alone, so a draw stays a function
//! of numbers the surface already has.

use std::f32::consts::TAU;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use servo_agent_plugin_sdk::palette::{Ground, Paint, Palette, Role, Tone};

use crate::palette_style::PaletteStyle;

/// The spokes and teeth of the mark, from its centre: both ends of each.
const STROKES: [[f32; 4]; 9] = [
    [63.0, 0.0, 309.0, 0.0],
    [178.84, 150.07, 236.71, 198.62],
    [40.54, 229.92, 53.66, 304.31],
    [-31.5, 54.56, -154.5, 267.6],
    [-219.38, 79.85, -290.37, 105.68],
    [-219.38, -79.85, -290.37, -105.68],
    [-31.5, -54.56, -154.5, -267.6],
    [40.54, -229.92, 53.66, -304.31],
    [178.84, -150.07, 236.71, -198.62],
];

/// The rim and the hub.
const RINGS: [f32; 2] = [233.46, 63.0];

/// Half the width of every line of the mark.
const HALF_STROKE: f32 = 22.0;

/// How far from its centre the mark reaches on screen in any pose: the long spoke with
/// its round end, and what the nearer side of a sway gains by being nearer.
const REACH: f32 = 354.0;

/// How deep the mark is, and how many slices of that depth a line of sight is tried at.
const DEPTH: f32 = 64.0;
const SLICES: u8 = 10;

/// How far the eye is from the mark, which is what makes its nearer edge the larger.
const EYE: f32 = 2600.0;

/// How far the mark sways to either side, and how far it leans back, in radians.
const SWAY: f32 = 0.593;
const LEAN: f32 = 0.244;

/// How long one sway there and back takes, and one turn of the mark.
const SWAY_MS: u64 = 16_000;
const TURN_MS: u64 = 60_000;

/// One tick of the surface.
const TICK_MS: u64 = 33;

/// How many ticks a pose holds: about ten poses a second, which reads as motion and
/// draws a third as often as the surface ticks.
pub(crate) const EVERY: u64 = 3;

/// The most rows the mark takes, and the fewest it is still a mark in.
const TALLEST: u16 = 24;
const SHORTEST: u16 = 12;

/// The rows under the mark that are not its own: the tip, and a row clear above it.
const BELOW: u16 = 2;

/// How much of the faint tone is in the face and in the side, in percent. The rest is
/// the page, so the mark stays behind everything that is said on it.
const FACE: u16 = 40;
const SIDE: u16 = 20;

/// What a line of sight meets first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Face {
    Front,
    Side,
}

/// Where the mark stands at one moment.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pose {
    /// How far it has swayed about its upright axis, in radians.
    sway: f32,
    /// How far it has turned in its own plane.
    turn: f32,
}

impl Pose {
    /// The pose after `ticks` of the surface.
    pub(crate) fn at(ticks: u64) -> Self {
        let ms = (ticks / EVERY * EVERY).wrapping_mul(TICK_MS);
        let part = |of: u64| (ms % of) as f32 / of as f32 * TAU;
        Self {
            sway: -SWAY * part(SWAY_MS).cos(),
            turn: part(TURN_MS),
        }
    }

    /// What the line of sight through the point `(x, y)` of the screen meets, in the
    /// mark's own units from the middle of it.
    fn meets(self, x: f32, y: f32) -> Option<Face> {
        let (sin_sway, cos_sway) = self.sway.sin_cos();
        let (sin_lean, cos_lean) = LEAN.sin_cos();
        let (sin_turn, cos_turn) = self.turn.sin_cos();
        // How far behind its face a point of the line is, by how far along the line.
        let at_eye = sin_sway * x - cos_sway * sin_lean * y;
        let per_step = at_eye / EYE + cos_sway * cos_lean;
        (0..=SLICES).find_map(|slice| {
            let behind = DEPTH * f32::from(slice) / f32::from(SLICES);
            let along = (behind - at_eye) / per_step;
            let spread = 1.0 + along / EYE;
            let (across, down) = (x * spread, y * spread);
            let u = cos_sway * across + sin_sway * sin_lean * down - sin_sway * cos_lean * along;
            let v = cos_lean * down + sin_lean * along;
            // The turn is undone, so the mark itself never moves.
            let on = on_mark(u * cos_turn + v * sin_turn, v * cos_turn - u * sin_turn);
            on.then_some(if slice == 0 { Face::Front } else { Face::Side })
        })
    }
}

/// Whether `(u, v)`, from the centre of the flat mark, is on one of its lines.
fn on_mark(u: f32, v: f32) -> bool {
    let out = u.hypot(v);
    if out > REACH {
        return false;
    }
    let on_stroke = |[x1, y1, x2, y2]: &[f32; 4]| {
        let (along_x, along_y) = (x2 - x1, y2 - y1);
        let part =
            ((u - x1) * along_x + (v - y1) * along_y) / (along_x * along_x + along_y * along_y);
        let part = part.clamp(0.0, 1.0);
        (u - x1 - part * along_x).hypot(v - y1 - part * along_y) <= HALF_STROKE
    };
    RINGS.iter().any(|ring| (out - ring).abs() <= HALF_STROKE) || STROKES.iter().any(on_stroke)
}

/// The bit of each dot of a braille cell, by its column and row.
const DOTS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];

/// The mark in `rows` rows of twice as many cells, row by row: the glyph of each cell
/// that has a dot, and which face it shows.
pub(crate) fn cells(rows: u16, pose: Pose) -> Vec<Option<(char, Face)>> {
    let cols = rows * 2;
    // A cell is twice as tall as it is wide and has twice as many dots down as across,
    // so the dots are square.
    let unit = 2.0 * REACH / f32::from(rows * 4);
    let mut cells = Vec::with_capacity(usize::from(cols) * usize::from(rows));
    for row in 0..rows {
        for col in 0..cols {
            let (mut bits, mut front) = (0u8, false);
            for (dx, column) in (0u16..).zip(DOTS) {
                for (dy, bit) in (0u16..).zip(column) {
                    let (across, down) = (col * 2 + dx, row * 4 + dy);
                    let x = (f32::from(across) + 0.5 - f32::from(cols)) * unit;
                    let y = (f32::from(down) + 0.5 - f32::from(rows * 2)) * unit;
                    match pose.meets(x, y) {
                        Some(Face::Front) => {
                            bits |= bit;
                            front = true;
                        }
                        Some(Face::Side) if (across + down).is_multiple_of(2) => bits |= bit,
                        _ => {}
                    }
                }
            }
            let glyph = char::from_u32(0x2800 + u32::from(bits)).filter(|_| bits != 0);
            let face = if front { Face::Front } else { Face::Side };
            cells.push(glyph.map(|glyph| (glyph, face)));
        }
    }
    cells
}

/// Where the mark goes in `area`, which is the transcript of an empty conversation, or
/// nothing where it would be too small to be a mark.
pub(crate) fn place(area: Rect) -> Option<Rect> {
    let height = area.height.saturating_sub(BELOW).min(TALLEST);
    let width = height * 2;
    (height >= SHORTEST && width <= area.width).then(|| Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - BELOW - height) / 2,
        width,
        height,
    })
}

/// What the face and the side are drawn in, or nothing where there is no colour to keep
/// the mark behind the words with.
fn tones(palette: &Palette) -> Option<(Style, Style)> {
    match palette.paint(Role::Faint) {
        Paint::Foreground(Tone::Rgb(r, g, b)) => {
            // Without a page of its own the theme was still made for one of these.
            let page = palette
                .theme()
                .page()
                .unwrap_or(match palette.theme().ground() {
                    Ground::Dark => (0x17, 0x15, 0x1c),
                    Ground::Paper => (0xff, 0xff, 0xff),
                });
            let mixed = |share: u16| {
                let of = |page: u8, tone: u8| {
                    ((u16::from(page) * (100 - share) + u16::from(tone) * share) / 100) as u8
                };
                Style::new().fg(Color::Rgb(of(page.0, r), of(page.1, g), of(page.2, b)))
            };
            Some((mixed(FACE), mixed(SIDE)))
        }
        // The sixteen slots have nothing fainter, so both faces are the faint one.
        Paint::Foreground(_) => Some((palette.style(Role::Faint), palette.style(Role::Faint))),
        _ => None,
    }
}

/// Whether a surface drawn with `palette` has a mark at all.
pub(crate) fn shows(palette: &Palette) -> bool {
    tones(palette).is_some()
}

/// Draw the mark as it stands after `ticks` in the middle of `area`.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, ticks: u64, palette: &Palette) {
    let (Some(at), Some((front, side))) = (place(area), tones(palette)) else {
        return;
    };
    let buffer = frame.buffer_mut();
    let places = (at.y..at.bottom()).flat_map(|y| (at.x..at.right()).map(move |x| (x, y)));
    for (place, cell) in places.zip(cells(at.height, Pose::at(ticks))) {
        if let (Some((glyph, face)), Some(drawn)) = (cell, buffer.cell_mut(place)) {
            drawn.set_char(glyph).set_style(match face {
                Face::Front => front,
                Face::Side => side,
            });
        }
    }
}

#[cfg(test)]
mod tests;
