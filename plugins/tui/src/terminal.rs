//! The terminal the surface owns, and giving it back.
//!
//! Raw mode and the alternate screen are process-wide, so the only safe number of
//! owners is one, and the alternative to giving them back is a shell that echoes
//! nothing after servo exits. Both the ordinary path and the panicking one restore:
//! a panic while the alternate screen is up would otherwise leave the reason for it
//! on a screen nobody can read. A panic that is caught upstream and survived leaves
//! the screen to be taken back, which is what `Screen::reclaim` is for.

use std::future::poll_fn;
use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crossterm::cursor::{Hide, SetCursorStyle, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange, Event,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::style::Print;
use crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, supports_keyboard_enhancement,
};
use futures::stream::BoxStream;
use tokio::sync::oneshot;

use crate::daylight::Daylight;
use crate::reader::{Paused, Reader};

/// Whether this process pushed the keyboard flags, so the panic hook knows to pop
/// them. The hook outlives the screen it was installed for.
static ENHANCED: AtomicBool = AtomicBool::new(false);

/// Whether the terminal reports keys in full: it answered the keyboard-enhancement
/// query and the flags were pushed, so it tells Ctrl+Enter from Enter and reports a
/// modifier key going down and up on its own.
///
/// A terminal that did not keeps sending Ctrl+Enter as a plain Enter or a bare
/// newline, so a hint that names it would name a key the reader cannot press, and
/// it never says that Ctrl or Option is held, so a control that follows the key has
/// nothing to follow.
pub(crate) fn enhanced_keys() -> bool {
    ENHANCED.load(Ordering::Relaxed)
}

/// How many times the panic hook has given the terminal back.
///
/// A hook runs for every panic, and not every panic is the end of the process: one
/// a plugin's hook raises is caught at the loop boundary and the turn goes on
/// (`core/src/hooks.rs`). Restoring is still what the hook must do — nothing else
/// knows a panic on another thread happened — so the count is how a surface that
/// survived one finds that it is drawing on the shell's screen in cooked mode and
/// takes the terminal back.
static RESTORED: AtomicU64 = AtomicU64::new(0);

/// Whether this process gave the caret a shape of its own, so that whoever gives the
/// terminal back knows to undo it.
static SHAPED: AtomicBool = AtomicBool::new(false);

/// Whether this process gave the mouse a shape of its own.
static HANDED: AtomicBool = AtomicBool::new(false);

/// How the caret is drawn, which says the mode of vim editing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Caret {
    /// As the terminal draws it.
    Own,
    Block,
    Bar,
}

/// How far taking the terminal got, so giving it back undoes what was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Taken {
    /// Nothing, which is also what a screen already given back is.
    Nothing,
    /// Raw mode, and nothing on the screen yet.
    Raw,
    /// Raw mode and the alternate screen, with pastes as pastes.
    Screen,
}

/// The terminal in raw mode on the alternate screen, restored when dropped.
#[derive(Debug)]
pub(crate) struct Screen {
    taken: Taken,
    /// The count of panic-hook restores that had happened when the terminal was
    /// last taken, so one that happened since is one to take it back from.
    epoch: u64,
    /// Whether the terminal has said it can report keys in full. Asked once, so taking
    /// it back after an editor does not wait for it to answer again.
    reports_keys: bool,
    /// The caret as it was last asked for, since the terminal was taken.
    caret: Caret,
    /// Whether the mouse is a hand.
    hand: bool,
}

impl Screen {
    /// Take the terminal: raw input, the alternate screen, and pastes as pastes.
    ///
    /// Bracketed paste matters more than it looks: without it a pasted multi-line
    /// block arrives as keystrokes, and the newline in the middle of it sends the
    /// first line before the rest has been drawn.
    ///
    /// The guard exists before the terminal is taken, so a failure half way through
    /// taking it is undone by the same restore an ordinary session ends with: raw
    /// mode that was entered, and escapes that landed before a write after them
    /// failed, are the terminal's state whatever the call answered, and only the
    /// guard knows to give them back.
    pub(crate) fn enter() -> io::Result<Self> {
        let mut screen = Self {
            taken: Taken::Nothing,
            epoch: RESTORED.load(Ordering::SeqCst),
            reports_keys: false,
            caret: Caret::Own,
            hand: false,
        };
        match screen.take() {
            Ok(()) => {
                install_hook();
                Ok(screen)
            }
            Err(error) => {
                screen.restore();
                Err(error)
            }
        }
    }

    /// A screen that took nothing, so it gives nothing back: a test's surface
    /// draws into nothing and must leave the terminal running the tests alone.
    #[cfg(test)]
    pub(crate) fn untaken() -> Self {
        Self {
            taken: Taken::Nothing,
            epoch: RESTORED.load(Ordering::SeqCst),
            reports_keys: false,
            caret: Caret::Own,
            hand: false,
        }
    }

    fn take(&mut self) -> io::Result<()> {
        self.caret = Caret::Own;
        self.hand = false;
        // Read before anything is taken: a restore that lands while this runs has
        // to leave the count ahead of the epoch, so the surface takes the terminal
        // back again rather than recording a restore that undid its own take.
        let previous = self.epoch;
        self.epoch = RESTORED.load(Ordering::SeqCst);
        let taken = self.mark();
        if taken.is_err() {
            // A take that failed restored nothing, so the count now says the
            // restore was dealt with when it was not: every later frame would see
            // matching epochs and the surface would go on drawing in cooked mode.
            // Keeping the epoch it had leaves the next frame a reason to retry.
            self.epoch = previous;
        }
        taken
    }

    /// The terminal itself: raw mode, the alternate screen, and the flags a
    /// shift-enter needs when the terminal has said it knows them.
    fn mark(&mut self) -> io::Result<()> {
        enable_raw_mode()?;
        self.taken = Taken::Raw;
        // Marked taken before the escapes are written, not after: a write that
        // lands only partly -- the alternate screen entered, the rest of it not --
        // still changed the terminal, and `?` here would leave the guard thinking
        // nothing past raw mode needs giving back.
        self.taken = Taken::Screen;
        // The terminal's own scrollback is hidden behind the alternate screen, so without
        // mouse reports a transcript longer than the screen could not be moved at all.
        // Presses and the wheel (`?1000h`) come with SGR coordinates (`?1006h`). Any-motion
        // (`?1003h`) says what the mouse is over: such a report only notes a cell, and a
        // frame is drawn when that is over something else that takes a click.
        execute!(
            stdout(),
            EnterAlternateScreen,
            Clear(ClearType::All),
            EnableBracketedPaste,
            // Who is in another window is told what they would miss. A key held to record
            // may also be let go there, which nobody reports.
            EnableFocusChange,
            Print("\x1b[?1000h\x1b[?1003h\x1b[?1006h"),
            Hide,
            // The screen that was just cleared had them.
            Print(crate::pictures::cleared())
        )?;
        self.push_keyboard_flags();
        Ok(())
    }

    /// Draw the caret as `caret` says, or as the terminal does for `None`. Nothing is
    /// written unless that changes it, so a surface that never asks writes nothing.
    pub(crate) fn point(&mut self, caret: Option<Caret>) {
        let caret = caret.unwrap_or(Caret::Own);
        if self.taken != Taken::Screen || self.caret == caret {
            return;
        }
        let style = match caret {
            Caret::Own => SetCursorStyle::DefaultUserShape,
            Caret::Block => SetCursorStyle::SteadyBlock,
            Caret::Bar => SetCursorStyle::SteadyBar,
        };
        // Marked first: one that was written in part has to be given back too.
        SHAPED.store(true, Ordering::Relaxed);
        if execute!(stdout(), style).is_ok() {
            self.caret = caret;
        }
    }

    /// Show the mouse as a hand, over what takes a click, or as the arrow it is.
    pub(crate) fn hand(&mut self, hand: bool) {
        if self.taken != Taken::Screen || self.hand == hand {
            return;
        }
        // Marked first, as the caret is.
        HANDED.store(true, Ordering::Relaxed);
        let shape = if hand { "pointer" } else { "default" };
        if execute!(stdout(), Print(format!("\x1b]22;{shape}\x1b\\"))).is_ok() {
            self.hand = hand;
        }
    }

    /// Whether the terminal is this surface's.
    pub(crate) fn is_taken(&self) -> bool {
        self.taken == Taken::Screen && self.epoch == RESTORED.load(Ordering::SeqCst)
    }

    /// Write `sequence`, which draws nothing, while the terminal is this surface's.
    pub(crate) fn tell(&self, sequence: &str) {
        if !sequence.is_empty() && self.is_taken() {
            // One that is lost is no reason to end the surface.
            let _ = execute!(stdout(), Print(sequence));
        }
    }

    /// Take in whether the terminal can report keys in full, and have it do so.
    ///
    /// One given back while it was being asked is the shell's, and one a panic gave away
    /// is until [`Screen::reclaim`] has it again: neither is told anything, and the next
    /// take is what tells it.
    pub(crate) fn hear_keyboard(&mut self, reports_keys: bool) {
        self.reports_keys = reports_keys;
        if self.is_taken() {
            self.push_keyboard_flags();
        }
    }

    /// Have the terminal report keys in full, when it can.
    ///
    /// Shift-Enter is the line break a prompt is written with, and without
    /// these flags a terminal sends it as a plain Enter: the prompt is sent
    /// instead of the line being continued. A terminal that does not offer
    /// them keeps Ctrl-J, which needs no flags to be told apart.
    ///
    /// The rest are what lets the send control follow a held Ctrl or Option:
    /// a bare modifier is only reported when every key is, and its release only
    /// with event types. Reporting every key sends the keys that type text as
    /// escape codes too, and `REPORT_ALTERNATE_KEYS` is what carries a shifted
    /// character through them (`!` for Shift+1). The terminal's own composed
    /// text (an AltGr character, a dead key) is the part this reader has no
    /// field for, so a terminal that composes text that way types it wrong.
    fn push_keyboard_flags(&self) {
        if !self.reports_keys || ENHANCED.load(Ordering::Relaxed) {
            return;
        }
        let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
            | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS;
        if execute!(stdout(), PushKeyboardEnhancementFlags(flags)).is_ok() {
            ENHANCED.store(true, Ordering::Relaxed);
        }
    }

    /// Take the terminal back after a panic gave it away, answering whether it did.
    ///
    /// A panic that was caught upstream — a plugin's hook panicking is one the turn
    /// survives — leaves the surface drawing on the shell's screen, in cooked mode,
    /// with nothing hidden. Nothing about the frame that was half drawn when it
    /// happened survives either, so the caller draws in full rather than asking a
    /// terminal whose alternate screen is empty to keep what it had.
    pub(crate) fn reclaim(&mut self) -> bool {
        // Read once, so a restore that completes between this and the re-take
        // leaves the count ahead of the epoch and the next frame reclaims again.
        let restored = RESTORED.load(Ordering::SeqCst);
        if self.taken == Taken::Nothing || self.epoch == restored {
            return false;
        }
        // A re-take that fails leaves the terminal as the panic left it, which is
        // the cooked shell the surface was already drawing on: the next draw is
        // wrong, and crashing the surface over it is worse.
        self.take().is_ok()
    }

    /// Give the terminal to another program for a while: the shell's screen, in
    /// cooked mode, as it was before the surface took it.
    ///
    /// What the surface drew is gone from view and not from memory, so
    /// [`Screen::resume`] is followed by a redraw in full.
    pub(crate) fn suspend(&mut self) {
        self.restore();
    }

    /// Take the terminal back after [`Screen::suspend`].
    pub(crate) fn resume(&mut self) -> io::Result<()> {
        self.take()
    }

    /// Give the terminal back as it was. One that was given back already is left alone.
    pub(crate) fn restore(&mut self) {
        let taken = std::mem::replace(&mut self.taken, Taken::Nothing);
        if taken == Taken::Nothing {
            return;
        }
        pop_keyboard_flags();
        give_caret_back();
        give_pictures_back();
        let _ = disable_raw_mode();
        if taken == Taken::Screen {
            let _ = execute!(
                stdout(),
                Print("\x1b[?1003l\x1b[?1000l\x1b[?1006l"),
                DisableFocusChange,
                DisableBracketedPaste,
                LeaveAlternateScreen,
                Show
            );
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.restore();
    }
}

/// What the person types, pastes and scrolls, as the terminal reports it.
pub(crate) type Events = BoxStream<'static, io::Result<Event>>;

/// The one reader of the terminal, for the life of the process.
///
/// It is paused, and not dropped, while another program has the terminal: what it has read
/// by then is still handed over.
#[derive(Default)]
pub(crate) struct Keyboard {
    /// The terminal being asked how it reports keys, until it has answered or two seconds
    /// have gone by.
    asked: Option<oneshot::Receiver<bool>>,
    /// Opened on the first read, which has to be after the answer: crossterm reads the
    /// answer through what the thread reads, and opening one meanwhile would block.
    /// What is typed while it waits is kept there for it.
    events: Option<Events>,
    /// The thread that they come from, when that is the terminal itself.
    reader: Option<Reader>,
    /// Holds that thread for good, once the terminal was given back.
    left: Option<Paused>,
    /// Picks out what the terminal says of its page.
    pub(crate) daylight: Daylight,
}

impl Keyboard {
    /// A keyboard whose events are `events`.
    pub(crate) fn reading(events: Option<Events>) -> Self {
        Self {
            asked: None,
            events,
            reader: None,
            left: None,
            daylight: Daylight::default(),
        }
    }

    /// A keyboard whose terminal has been asked, and answers through `asked`.
    #[cfg(test)]
    pub(crate) fn asked(asked: oneshot::Receiver<bool>, events: Events) -> Self {
        Self {
            asked: Some(asked),
            events: Some(events),
            reader: None,
            left: None,
            daylight: Daylight::default(),
        }
    }

    /// Ask the terminal whether it can report keys in full, off the thread that draws:
    /// one that never answers costs two seconds. Not asked once the stream reads.
    ///
    /// Not on the runtime's blocking pool either, which is waited for when the process ends:
    /// whoever leaves such a terminal would be kept until the two seconds are over.
    pub(crate) fn ask(&mut self) {
        if self.events.is_none() {
            let (answer, asked) = oneshot::channel();
            let ask = move || {
                let _ = answer.send(supports_keyboard_enhancement().unwrap_or(false));
            };
            // With no thread to ask on, the answer is dropped, which reads as a no.
            let _ = std::thread::Builder::new()
                .name("keyboard".to_owned())
                .spawn(ask);
            self.asked = Some(asked);
        }
    }

    /// The answer, given once. A wait that is dropped leaves it to the next one.
    pub(crate) async fn answer(&mut self) -> Option<bool> {
        let answer = self.asked.as_mut()?.await;
        self.asked = None;
        Some(answer.unwrap_or(false))
    }

    /// The next event, or `None` once the terminal is gone.
    pub(crate) async fn next(&mut self) -> Option<Event> {
        let reader = &mut self.reader;
        let events = self.events.get_or_insert_with(|| {
            let (reads, events) = Reader::start();
            *reader = Some(reads);
            events
        });
        poll_fn(|cx| self.daylight.poll(events, cx)).await
    }

    /// Whether nothing is left to read once [`Keyboard::next`] has nothing to hand over.
    pub(crate) fn is_through(&self) -> bool {
        self.reader.as_ref().is_none_or(Reader::is_through)
    }

    /// Leave the terminal to somebody else until what this comes to is dropped.
    pub(crate) fn pause(&self) -> impl Future<Output = Option<Paused>> + use<> {
        let paused = self.reader.as_ref().map(Reader::pause);
        async move {
            match paused {
                Some(paused) => Some(paused.await),
                None => None,
            }
        }
    }

    /// Read it no more, as `paused` has it already.
    pub(crate) fn leave_to(&mut self, paused: Option<Paused>) {
        self.left = paused;
    }

    /// Read until the terminal has said what it was asked of its page, for whoever gives it
    /// away: another reader would take the answer for what somebody typed.
    pub(crate) async fn hear_page(&mut self) {
        while self.daylight.is_out() && self.next().await.is_some() {}
    }
}

/// Restore the terminal before a panic message is printed, then print it.
fn install_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        pop_keyboard_flags();
        give_caret_back();
        give_pictures_back();
        let _ = disable_raw_mode();
        let _ = execute!(
            stdout(),
            Print("\x1b[?1003l\x1b[?1000l\x1b[?1006l"),
            DisableFocusChange,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
        // Counted once the terminal is the shell's again, not before: the count is
        // what a surface compares to decide whether it has to take the terminal
        // back, and one published at the start of a restore would let a surface
        // that retook it in the meantime record the restore as dealt with.
        RESTORED.fetch_add(1, Ordering::SeqCst);
        previous(info);
    }));
}

/// Give the caret its own shape back, once, on whichever path reaches it first.
fn give_caret_back() {
    if SHAPED.swap(false, Ordering::Relaxed) {
        let _ = execute!(stdout(), SetCursorStyle::DefaultUserShape);
    }
    // Nothing named is what kitty takes for its own shape. Ghostty goes back to its own
    // when the mouse reports end.
    if HANDED.swap(false, Ordering::Relaxed) {
        let _ = execute!(stdout(), Print("\x1b]22;\x1b\\"));
    }
}

/// Have the terminal free the pictures it was sent, while the screen they are on is up, and
/// give its tab the name it had.
fn give_pictures_back() {
    let sequence = crate::pictures::given_back() + &crate::tab::given_back();
    if !sequence.is_empty() {
        let _ = execute!(stdout(), Print(sequence));
    }
}

/// Give the keyboard flags back, once, on whichever path reaches them first.
fn pop_keyboard_flags() {
    if ENHANCED.swap(false, Ordering::Relaxed) {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
}
