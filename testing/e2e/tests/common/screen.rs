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
//! and off. Anything else is skipped rather than guessed at.

use unicode_width::UnicodeWidthChar;

/// A `cols` by `rows` grid, and the cursor on it.
#[derive(Debug)]
pub struct Screen {
    cols: usize,
    rows: usize,
    cells: Vec<Vec<char>>,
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
                    if next == '[' {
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
            if width == 2 && self.col + 1 < self.cols {
                self.cells[self.row][self.col + 1] = ' ';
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

    /// What the screen says, one line per row, with the padding trimmed.
    #[must_use]
    pub fn text(&self) -> String {
        self.cells
            .iter()
            .map(|row| row.iter().collect::<String>().trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::Screen;

    #[test]
    fn text_drawn_once_and_moved_around_is_still_on_the_screen() {
        let mut screen = Screen::new(20, 3);
        screen.feed("\u{1b}[2J\u{1b}[1;1Hhello\u{1b}[2;1Hworld");
        screen.feed("\u{1b}[1;1H\u{1b}[Kbye");
        assert_eq!(screen.text(), "bye\nworld\n");
    }

    #[test]
    fn a_wide_character_takes_two_cells() {
        let mut screen = Screen::new(6, 1);
        screen.feed("日\u{1b}[1;5Hx");
        assert_eq!(screen.text(), "日   x");
    }

    /// A write is a read from a pipe, so it can end anywhere.
    #[test]
    fn a_sequence_split_across_writes_still_positions_the_cursor() {
        let written = "\u{1b}[2J\u{1b}[1;1Hhello\u{1b}[2;1Hworld日";
        let mut expected = Screen::new(20, 3);
        expected.feed(written);
        for at in 0..=written.len() {
            if !written.is_char_boundary(at) {
                continue;
            }
            let mut screen = Screen::new(20, 3);
            screen.feed(&written[..at]);
            screen.feed(&written[at..]);
            assert_eq!(screen.text(), expected.text(), "split at {at}");
        }
    }

    #[test]
    fn a_private_mode_is_not_a_position() {
        let mut screen = Screen::new(8, 1);
        screen.feed("\u{1b}[?1049habc");
        assert_eq!(screen.text(), "abc");
    }
}
