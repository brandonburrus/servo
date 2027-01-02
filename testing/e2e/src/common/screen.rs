//! A terminal screen, rebuilt from what a program wrote to it.
//!
//! A full-screen program never prints its screen: it prints the *differences*
//! between one frame and the next, as cursor moves and cell writes. Comparing the
//! raw bytes against what the screen should say therefore fails on text that was
//! drawn once and left alone, which is most of it. This replays those differences
//! onto a grid so a test can assert on what a person would read.
//!
//! Only what `crossterm` and `ratatui` emit is handled: cursor position and
//! movement, erasing, and the private modes that switch the alternate screen on
//! and off. An `OSC` command is consumed whole. Anything else is skipped rather
//! than guessed at.

use unicode_width::UnicodeWidthChar;

/// A `cols` by `rows` grid, and the cursor on it.
#[derive(Debug)]
pub struct Screen {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<char>>,
    /// The cells that were written in reversed colors, as a selected row is without exact ones.
    reversed: Vec<Vec<bool>>,
    /// Whether what is written now is reversed.
    reverse: bool,
    row: usize,
    col: usize,
    /// The tail of a control sequence whose write ended before its last byte.
    pending: String,
    /// Whether the program is drawing on the alternate screen.
    alternate: bool,
    /// How many times the program switched the alternate screen on or off.
    alternate_switches: usize,
}

impl Screen {
    /// An empty screen of the given size.
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cells: vec![vec![' '; cols]; rows],
            reversed: vec![vec![false; cols]; rows],
            reverse: false,
            row: 0,
            col: 0,
            pending: String::new(),
            alternate: false,
            alternate_switches: 0,
        }
    }

    /// Whether the program is drawing on the alternate screen.
    #[must_use]
    pub fn alternate(&self) -> bool {
        self.alternate
    }

    /// How many times the program switched the alternate screen on or off.
    #[must_use]
    pub fn alternate_switches(&self) -> usize {
        self.alternate_switches
    }

    /// Apply some of what the program wrote.
    ///
    /// The program writes to a terminal, not to this screen, so a write can end
    /// anywhere — including the middle of a control sequence. What cannot be
    /// read yet is held for the next write instead of being mistaken for text.
    pub fn feed(&mut self, written: &str) {
        let mut input = std::mem::take(&mut self.pending);
        input.push_str(written);
        let mut rest = input.chars().peekable();
        while let Some(ch) = rest.next() {
            match ch {
                // Only `CSI` sequences carry anything this screen cares about; the
                // two-character escapes are all mode changes.
                '\u{1b}' => {
                    let Some(next) = rest.next() else {
                        self.pending.push('\u{1b}');
                        return;
                    };
                    // An operating system command, such as the link around a word:
                    // it draws nothing, and ends at `BEL` or `ESC \`.
                    if next == ']' {
                        let mut command = String::new();
                        let mut done = false;
                        while let Some(ch) = rest.next() {
                            if ch == '\u{7}' || (ch == '\u{1b}' && rest.next_if_eq(&'\\').is_some())
                            {
                                done = true;
                                break;
                            }
                            command.push(ch);
                        }
                        if !done {
                            self.pending.push_str("\u{1b}]");
                            self.pending.push_str(&command);
                            return;
                        }
                    } else if next == '[' {
                        let mut params = String::new();
                        let mut done = false;
                        for ch in rest.by_ref() {
                            if ch.is_ascii_alphabetic() || ch == '@' || ch == '`' || ch == '~' {
                                self.control(&params, ch);
                                done = true;
                                break;
                            }
                            params.push(ch);
                        }
                        if !done {
                            self.pending.push_str("\u{1b}[");
                            self.pending.push_str(&params);
                            return;
                        }
                    }
                }
                '\r' => self.col = 0,
                '\n' => self.row = (self.row + 1).min(self.rows - 1),
                '\t' => self.col = ((self.col / 8) + 1) * 8,
                ch if ch.is_control() => {}
                ch => self.put(ch),
            }
        }
    }

    /// Write one character at the cursor, which then moves past it.
    fn put(&mut self, ch: char) {
        let width = UnicodeWidthChar::width(ch).unwrap_or(1);
        if width == 0 {
            return;
        }
        if self.row < self.rows && self.col < self.cols {
            self.cells[self.row][self.col] = ch;
            self.reversed[self.row][self.col] = self.reverse;
            if width == 2 && self.col + 1 < self.cols {
                self.cells[self.row][self.col + 1] = ' ';
                self.reversed[self.row][self.col + 1] = self.reverse;
            }
        }
        self.col += width;
        if self.col >= self.cols {
            self.col = self.cols - 1;
        }
    }

    /// One control sequence, whose parameters and final byte have been read.
    fn control(&mut self, params: &str, final_byte: char) {
        // `?1049h` and friends are modes, not positions.
        if let Some(modes) = params.strip_prefix('?') {
            if modes.split(';').any(|mode| mode == "1049") && matches!(final_byte, 'h' | 'l') {
                self.alternate = final_byte == 'h';
                self.alternate_switches += 1;
            }
            return;
        }
        let numbers: Vec<usize> = params
            .split(';')
            .map(|number| number.parse().unwrap_or(0))
            .collect();
        let first = numbers.first().copied().unwrap_or(0);
        let second = numbers.get(1).copied().unwrap_or(0);
        match final_byte {
            'm' => self.look(&numbers),
            'H' | 'f' => {
                self.row = first.max(1).saturating_sub(1).min(self.rows - 1);
                self.col = second.max(1).saturating_sub(1).min(self.cols - 1);
            }
            'A' => self.row = self.row.saturating_sub(first.max(1)),
            'B' => self.row = (self.row + first.max(1)).min(self.rows - 1),
            'C' => self.col = (self.col + first.max(1)).min(self.cols - 1),
            'D' => self.col = self.col.saturating_sub(first.max(1)),
            'G' => self.col = first.max(1).saturating_sub(1).min(self.cols - 1),
            'd' => self.row = first.max(1).saturating_sub(1).min(self.rows - 1),
            'J' => match first {
                2 => self.cells = vec![vec![' '; self.cols]; self.rows],
                1 => self.clear_before(),
                _ => self.clear_after(),
            },
            'K' => {
                let line = &mut self.cells[self.row];
                match first {
                    1 => line[..=self.col.min(self.cols - 1)].fill(' '),
                    2 => line.fill(' '),
                    _ => line[self.col..].fill(' '),
                }
            }
            _ => {}
        }
    }

    /// What a change of colors and attributes says about reversing.
    fn look(&mut self, numbers: &[usize]) {
        let mut numbers = numbers.iter();
        while let Some(number) = numbers.next() {
            match number {
                0 | 27 => self.reverse = false,
                7 => self.reverse = true,
                // A color from the table has its number behind it, an exact one its three parts.
                38 | 48 | 58 => match numbers.next() {
                    Some(5) => drop(numbers.next()),
                    Some(2) => drop(numbers.nth(2)),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    /// Blank everything up to the cursor.
    fn clear_before(&mut self) {
        for row in 0..self.row {
            self.cells[row].fill(' ');
        }
        self.cells[self.row][..=self.col.min(self.cols - 1)].fill(' ');
    }

    /// Blank everything from the cursor on.
    fn clear_after(&mut self) {
        for row in (self.row + 1)..self.rows {
            self.cells[row].fill(' ');
        }
        self.cells[self.row][self.col..].fill(' ');
    }

    /// What the screen says, one line per row, with the padding trimmed. On a Mac, where the
    /// terminal draws the modifiers as symbols, they are spelled out here, so that a test
    /// reads the same keys on every system.
    #[must_use]
    pub fn text(&self) -> String {
        self.cells
            .iter()
            .map(|row| row.iter().collect::<String>().trim_end().to_owned())
            .map(|row| match cfg!(target_os = "macos") {
                true => row.replace('⌃', "Ctrl+").replace('⌥', "Option+"),
                false => row,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Whether a selected row starts with `words`, behind the edge of its box.
    #[must_use]
    pub fn selects(&self, words: &str) -> bool {
        self.cells
            .iter()
            .zip(&self.reversed)
            .any(|(cells, reversed)| {
                let selected = cells
                    .iter()
                    .zip(reversed)
                    .filter(|(_, reversed)| **reversed);
                let selected: String = selected.map(|(cell, _)| *cell).collect();
                selected.trim_start_matches(['│', ' ']).starts_with(words)
            })
    }

    /// Whether the surface has a session, so that a prompt goes to it at once: the row
    /// that teaches the keys names its model too, which is blank until there is one.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.text().lines().any(|row| {
            // The key for a new line is the one that the terminal can send.
            ["\\ Enter Newline", "Shift+Enter Newline"]
                .iter()
                .find_map(|hint| row.split_once(hint))
                .is_some_and(|(model, _)| !model.trim().is_empty())
        })
    }
}

#[cfg(test)]
mod tests;
