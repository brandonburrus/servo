//! The two lights that go around the border of the prompt.
//!
//! They stand half a turn apart: still at the top and the bottom while there is nothing to
//! send, drifting while a line waits, and quick with a trail behind each while a turn runs. One
//! speed and one brightness ease from state to state, so nothing jumps. A light only colors
//! cells of the border that a frame has already drawn, so it moves nothing and costs no layout.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};
use servo_agent_plugin_sdk::{PromptLights, Rgb};

use crate::app::App;

/// How long after a key the person still counts as typing.
const TYPES: Duration = Duration::from_millis(700);

/// The least time between two steps of lights that only drift. Under this they would move by
/// less than a cell, and each step draws the screen again.
const DRIFT: Duration = Duration::from_millis(120);

/// How many times as long a light is at rest as at work.
const RESTS: f32 = 2.0;

/// The parts of a trail, and how far each is behind the one before, of the whole way round.
const TRAIL: u8 = 5;
const BEHIND: f32 = 0.046;

/// What the lights show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doing {
    /// Nothing is typed, and no turn runs.
    Idle,
    Types,
    /// A line waits to be sent.
    Waits,
    Works,
}

impl Doing {
    /// How fast the lights go, in percent of the way round each second, how bright they are,
    /// and how much of a trail they have.
    fn aims(self) -> (f32, f32, f32) {
        match self {
            Self::Idle => (0.0, 0.42, 0.0),
            Self::Waits => (3.0, 0.72, 0.0),
            Self::Types => (5.5, 0.72, 0.0),
            Self::Works => (24.0, 1.0, 1.0),
        }
    }
}

/// Where the lights are and how they look.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lights {
    /// How far round they are, in percent, from the top and the bottom.
    at: f32,
    speed: f32,
    bright: f32,
    trail: f32,
    /// Where they come to rest.
    goal: Option<f32>,
    stepped: Option<Instant>,
    /// When a key was last pressed.
    typed: Option<Instant>,
}

impl Default for Lights {
    fn default() -> Self {
        let (speed, bright, trail) = Doing::Idle.aims();
        Self {
            at: 0.0,
            speed,
            bright,
            trail,
            goal: None,
            stepped: None,
            typed: None,
        }
    }
}

/// `from` on its way to `to`, after `passed` seconds of about `takes`.
fn eased(from: f32, to: f32, passed: f32, takes: f32) -> f32 {
    from + (to - from) * (1.0 - (-passed / takes).exp())
}

impl Lights {
    pub(crate) fn typed(&mut self) {
        self.typed = Some(Instant::now());
    }

    /// Move on to `now`. Says whether that changes what is drawn. Without `motion` they stay
    /// where they are and only their brightness changes, at once.
    fn step(&mut self, doing: Doing, motion: bool, now: Instant) -> bool {
        let (speed, bright, trail) = doing.aims();
        if !motion {
            let before = std::mem::replace(&mut self.bright, bright);
            (self.at, self.speed, self.trail, self.goal) = (0.0, 0.0, 0.0, None);
            return before != bright;
        }
        let settled = (self.bright - bright).abs() < 0.004 && (self.trail - trail).abs() < 0.004;
        if doing == Doing::Idle && settled && self.speed == 0.0 {
            self.stepped = None;
            return false;
        }
        let slow = settled && self.speed < 8.0 && doing != Doing::Works;
        let passed = self.stepped.map_or(Duration::ZERO, |last| now - last);
        if slow && self.stepped.is_some() && passed < DRIFT {
            return false;
        }
        self.stepped = Some(now);
        // After a pause they go on from where they were.
        let passed = passed.min(Duration::from_millis(200)).as_secs_f32();
        let sooner = |rises: bool, up: f32, down: f32| if rises { up } else { down };
        let takes = sooner(bright > self.bright, 0.3, 0.7);
        self.bright = eased(self.bright, bright, passed, takes);
        let takes = sooner(trail > self.trail, 0.7, 0.5);
        self.trail = eased(self.trail, trail, passed, takes);
        if doing == Doing::Idle {
            self.comes_to_rest(passed);
        } else {
            self.goal = None;
            let takes = sooner(speed > self.speed, 0.45, 0.9);
            self.speed = eased(self.speed, speed, passed, takes);
            self.at = (self.at + self.speed * passed) % 100.0;
        }
        true
    }

    /// Slow down to stand at the next top and bottom, without going past them.
    fn comes_to_rest(&mut self, passed: f32) {
        const PULL: f32 = 2.6;
        let ahead = (self.at + self.speed / PULL - 0.01) / 50.0;
        let goal = *self.goal.get_or_insert(ahead.ceil() * 50.0);
        // In small steps, since a long one would go too far.
        for _ in 0..4 {
            let passed = passed / 4.0;
            let pull = PULL * PULL * (goal - self.at) - 2.0 * PULL * self.speed;
            self.speed += pull * passed;
            self.at += self.speed * passed;
        }
        if (goal - self.at).abs() < 0.1 && self.speed.abs() < 0.2 {
            (self.at, self.speed, self.goal) = (0.0, 0.0, None);
        }
    }

    /// Color the border of the field at `area`, whose cells are in `border`, on a page of
    /// `page`. What else stands on the border, such as a title, keeps its color.
    pub(crate) fn paint(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        border: Style,
        page: Rgb,
        lights: PromptLights,
    ) {
        let (Some(Color::Rgb(r, g, b)), true) = (border.fg, area.width > 2 && area.height > 2)
        else {
            return;
        };
        let tones = Tones::on(page, (r, g, b), lights == PromptLights::Rainbow);
        let (width, rows) = (f32::from(area.width), f32::from(area.height - 2));
        // A row is as high as two cells are wide.
        let round = 2.0 * width + 4.0 * rows;
        let mut color = |x: u16, y: u16, along: f32| {
            let Some(cell) = buffer.cell_mut(Position::new(x, y)) else {
                return;
            };
            let edge = matches!(cell.symbol(), "─" | "│" | "╭" | "╮" | "╰" | "╯");
            if edge && Some(cell.fg) == border.fg {
                let from_top = (along - (width - 1.0) / 2.0).rem_euclid(round);
                cell.fg = self.tone(from_top, round, width, &tones);
            }
        };
        let (right, bottom) = (area.right() - 1, area.bottom() - 1);
        for x in 0..area.width {
            let along = f32::from(x);
            color(area.x + x, area.y, along);
            let along = width + 2.0 * rows + (width - 1.0 - along);
            color(area.x + x, bottom, along);
        }
        for row in 0..area.height - 2 {
            let y = area.y + 1 + row;
            let down = 2.0 * f32::from(row) + 1.0;
            color(right, y, width + down);
            color(area.x, y, 2.0 * width + 4.0 * rows - down);
        }
    }

    /// The color of the cell that is `along` the border, which is `round` cells long, in a
    /// field of `width`.
    fn tone(&self, along: f32, round: f32, width: f32, tones: &Tones) -> Color {
        let reach = (width * 0.12).max(5.0);
        let mut tone = tones.rim;
        // The end of a trail first, so that the light is on top.
        for part in (0..=TRAIL).rev() {
            let light = part == 0;
            if !light && self.trail < 0.01 {
                continue;
            }
            let nth = f32::from(part);
            let reach = match light {
                true => reach * (1.0 + (RESTS - 1.0) * (1.0 - self.trail)),
                false => reach * 0.85,
            };
            for half in [0.0, 0.5] {
                let at = (self.at / 100.0 + half - nth * self.trail * BEHIND).rem_euclid(1.0);
                let away = (along / round - at).abs();
                let away = away.min(1.0 - away) * round / reach;
                let full = if light { 0.3 } else { 0.4 };
                let falls = ((1.0 - away) / (1.0 - full)).clamp(0.0, 1.0);
                let strength = match light {
                    true => (self.bright * 0.62 + 0.38) * 1.15,
                    false if tones.rainbow => self.trail * 0.9,
                    false => self.trail * (0.95 - 0.15 * nth),
                };
                let over = if light || !tones.rainbow {
                    tones.light
                } else {
                    tones.trail[usize::from(part) - 1]
                };
                let strength = (falls * strength).min(1.0);
                for (under, over) in tone.iter_mut().zip(over) {
                    *under += (over - *under) * strength;
                }
            }
        }
        let [r, g, b] = tone.map(|part| part.round() as u8);
        Color::Rgb(r, g, b)
    }
}

type Tone = [f32; 3];

/// The colors of the border and its lights on one page.
struct Tones {
    /// The border between the lights: quieter than without them, so that they stand out.
    rim: Tone,
    light: Tone,
    trail: [Tone; TRAIL as usize],
    rainbow: bool,
}

impl Tones {
    fn on(page: Rgb, border: Rgb, rainbow: bool) -> Self {
        let tone = |(r, g, b): Rgb| [r, g, b].map(f32::from);
        let paper = u16::from(page.0) + u16::from(page.1) + u16::from(page.2) > 382;
        let (keeps, light, trail) = match paper {
            true => (
                0.72,
                (0x48, 0xaa, 0xae),
                [
                    (0x03, 0x7d, 0x71),
                    (0x0a, 0x66, 0xd8),
                    (0x97, 0x47, 0xff),
                    (0xf2, 0x0d, 0xbd),
                    (0xa3, 0x52, 0x00),
                ],
            ),
            false => (
                0.84,
                (0xa5, 0xec, 0xf2),
                [
                    (0x5c, 0xb2, 0xaa),
                    (0x5f, 0xa8, 0xf5),
                    (0xa0, 0x78, 0xe1),
                    (0xde, 0x5d, 0xba),
                    (0xea, 0xb0, 0x53),
                ],
            ),
        };
        let (page, border) = (tone(page), tone(border));
        let rim = std::array::from_fn(|part| page[part] + (border[part] - page[part]) * keeps);
        Self {
            rim,
            light: tone(light),
            trail: trail.map(tone),
            rainbow,
        }
    }
}

impl App {
    /// Move the lights of the prompt on. Says whether that changes what is drawn.
    pub(crate) fn lights_go(&mut self) -> bool {
        if self.look.prompt_lights == PromptLights::None || self.palette.ground().is_none() {
            return false;
        }
        let now = Instant::now();
        let types = |typed: Instant| now.duration_since(typed) < TYPES;
        let doing = match () {
            () if self.status.busy() => Doing::Works,
            () if self.input.text().is_empty() => Doing::Idle,
            () if self.lights.typed.is_some_and(types) => Doing::Types,
            () => Doing::Waits,
        };
        // Nobody sees them drift behind another window.
        if doing == Doing::Waits && self.passing.is_away() {
            return false;
        }
        self.lights.step(doing, self.look.motion, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Rgb = (0x17, 0x15, 0x1c);
    const DIM: Style = Style::new().fg(Color::Rgb(0x98, 0x98, 0x98));

    fn after(lights: &mut Lights, clock: &mut Instant, doing: Doing, ms: u64) -> usize {
        let mut drawn = 0;
        for _ in 0..ms / 33 {
            *clock += Duration::from_millis(33);
            drawn += usize::from(lights.step(doing, true, *clock));
        }
        drawn
    }

    /// The border of a field of 60 by 3 with a title on it, by cell.
    fn painted(lights: &Lights, kind: PromptLights) -> Buffer {
        let area = Rect::new(0, 0, 60, 3);
        let mut buffer = Buffer::empty(area);
        buffer.set_string(0, 0, format!("╭{}╮", "─".repeat(58)), DIM);
        buffer.set_string(0, 1, format!("│{}│", " ".repeat(58)), DIM);
        buffer.set_string(0, 2, format!("╰{}╯", "─".repeat(58)), DIM);
        buffer.set_string(4, 0, "Title", DIM);
        lights.paint(&mut buffer, area, DIM, PAGE, kind);
        buffer
    }

    fn green(buffer: &Buffer, x: u16, y: u16) -> u8 {
        match buffer[(x, y)].fg {
            Color::Rgb(_, green, _) => green,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_empty_prompt_has_still_lights_at_the_top_and_the_bottom() {
        let mut lights = Lights::default();
        assert_eq!(
            after(&mut lights, &mut Instant::now(), Doing::Idle, 5_000),
            0
        );
        let buffer = painted(&lights, PromptLights::Monotone);
        for y in [0, 2] {
            assert!(green(&buffer, 30, y) > 0xb0, "{y}");
            assert!(green(&buffer, 1, y) < 0x90, "{y}");
        }
        assert_eq!(buffer[(5, 0)].fg, DIM.fg.expect("a color"), "the title");
    }

    #[test]
    fn they_go_round_with_the_work_and_come_back_to_rest() {
        let (mut lights, mut clock) = (Lights::default(), Instant::now());
        after(&mut lights, &mut clock, Doing::Works, 3_000);
        assert!((lights.speed - 24.0).abs() < 1.0, "{lights:?}");
        assert!(lights.trail > 0.9, "{lights:?}");
        after(&mut lights, &mut clock, Doing::Idle, 6_000);
        assert_eq!((lights.at, lights.speed), (0.0, 0.0), "{lights:?}");
        assert_eq!(after(&mut lights, &mut clock, Doing::Idle, 1_000), 0);
    }

    #[test]
    fn a_line_that_waits_draws_less_often() {
        let (mut lights, mut clock) = (Lights::default(), Instant::now());
        after(&mut lights, &mut clock, Doing::Waits, 5_000);
        let drawn = after(&mut lights, &mut clock, Doing::Waits, 10_000);
        assert!((50..=85).contains(&drawn), "{drawn}");
    }

    #[test]
    fn only_a_rainbow_has_other_colors_in_its_trail() {
        let (mut lights, mut clock) = (Lights::default(), Instant::now());
        after(&mut lights, &mut clock, Doing::Works, 3_000);
        let warm = |kind| {
            let buffer = painted(&lights, kind);
            (0..60).any(|x| {
                [0, 2].into_iter().any(|y| match buffer[(x, y)].fg {
                    Color::Rgb(r, _, b) => r > b.saturating_add(0x30),
                    _ => false,
                })
            })
        };
        assert!(warm(PromptLights::Rainbow));
        assert!(!warm(PromptLights::Monotone));
    }

    #[test]
    fn without_motion_they_stand_still() {
        let mut lights = Lights::default();
        let now = Instant::now();
        assert!(lights.step(Doing::Works, false, now));
        assert!(!lights.step(Doing::Works, false, now + TYPES));
        assert_eq!((lights.at, lights.trail), (0.0, 0.0));
    }
}
