//! The terminal the surface owns, and giving it back.
//!
//! Raw mode and the alternate screen are process-wide, so the only safe number of
//! owners is one, and the alternative to giving them back is a shell that echoes
//! nothing after servo exits. Both the ordinary path and the panicking one restore:
//! a panic while the alternate screen is up would otherwise leave the reason for it
//! on a screen nobody can read.

use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    supports_keyboard_enhancement,
};

/// Whether this process pushed the keyboard flags, so the panic hook knows to pop
/// them. The hook outlives the screen it was installed for.
static ENHANCED: AtomicBool = AtomicBool::new(false);

/// The terminal in raw mode on the alternate screen, restored when dropped.
#[derive(Debug)]
pub(crate) struct Screen {
    restored: bool,
}

impl Screen {
    /// Take the terminal: raw input, the alternate screen, and pastes as pastes.
    ///
    /// Bracketed paste matters more than it looks: without it a pasted multi-line
    /// block arrives as keystrokes, and the newline in the middle of it sends the
    /// first line before the rest has been drawn.
    pub(crate) fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(error) = execute!(stdout(), EnterAlternateScreen, EnableBracketedPaste, Hide) {
            let _ = disable_raw_mode();
            return Err(error);
        }
        // Shift-Enter is the line break a prompt is written with, and without
        // these flags a terminal sends it as a plain Enter: the prompt is sent
        // instead of the line being continued. A terminal that does not offer
        // them keeps Ctrl-J, which needs no flags to be told apart.
        if supports_keyboard_enhancement().unwrap_or(false) {
            let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
            if execute!(stdout(), PushKeyboardEnhancementFlags(flags)).is_ok() {
                ENHANCED.store(true, Ordering::Relaxed);
            }
        }
        install_hook();
        Ok(Self { restored: false })
    }

    fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        pop_keyboard_flags();
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show);
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Restore the terminal before a panic message is printed, then print it.
fn install_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        pop_keyboard_flags();
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show);
        previous(info);
    }));
}

/// Give the keyboard flags back, once, on whichever path reaches them first.
fn pop_keyboard_flags() {
    if ENHANCED.swap(false, Ordering::Relaxed) {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
}
