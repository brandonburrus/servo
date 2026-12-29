//! Frames that reach the terminal in one piece.
//!
//! What a frame writes is held until it is complete, and then goes out in one write between
//! the two marks of synchronized output (mode 2026). A terminal that knows them shows the
//! frame at once, so a half-drawn one is never seen; one that does not ignores them. A frame
//! that a panic cut off is never written, so no terminal is left waiting for its end.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

/// The one of the process's terminal.
pub(crate) static DRAWING: LazyLock<Drawing> = LazyLock::new(Drawing::default);

/// Whether a frame is being written, for the one who draws and for the [`Whole`] it draws to.
#[derive(Clone, Debug, Default)]
pub(crate) struct Drawing(Arc<AtomicBool>);

impl Drawing {
    /// A frame begins, and ends when what this gives is dropped.
    pub(crate) fn begin(&self) -> impl Drop + use<> {
        struct Ends(Drawing);
        impl Drop for Ends {
            fn drop(&mut self) {
                self.0.0.store(false, Ordering::Relaxed);
            }
        }
        self.0.store(true, Ordering::Relaxed);
        Ends(self.clone())
    }

    fn goes_on(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A writer that holds a frame back until the first flush after it.
pub(crate) struct Whole<W> {
    out: W,
    drawing: Drawing,
    /// The frame so far, behind its first mark.
    held: Vec<u8>,
}

impl<W: Write> Whole<W> {
    pub(crate) fn new(out: W, drawing: Drawing) -> Self {
        Self {
            out,
            drawing,
            held: BEGIN.to_vec(),
        }
    }
}

impl<W: Write> Write for Whole<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.held.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.drawing.goes_on() {
            return Ok(());
        }
        if self.held.len() > BEGIN.len() {
            self.held.extend_from_slice(END);
            let sent = self.out.write_all(&self.held);
            // What could not be written is not tried again: the next frame is drawn over it.
            self.held.truncate(BEGIN.len());
            sent?;
        }
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// What reached the terminal, one entry for each write.
    #[derive(Clone, Default)]
    struct Terminal(Arc<Mutex<Vec<String>>>);

    impl Write for Terminal {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let text = String::from_utf8_lossy(bytes).into_owned();
            self.0.lock().expect("a terminal").push(text);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_frame_is_one_write_between_its_marks() {
        let terminal = Terminal::default();
        let drawing = Drawing::default();
        let mut whole = Whole::new(terminal.clone(), drawing.clone());

        let frame = drawing.begin();
        for piece in ["one", "two"] {
            whole.write_all(piece.as_bytes()).expect("held");
            whole.flush().expect("held");
        }
        assert!(terminal.0.lock().expect("a terminal").is_empty());
        drop(frame);
        whole.flush().expect("written");
        whole.flush().expect("nothing is left");

        let written = terminal.0.lock().expect("a terminal").clone();
        assert_eq!(written, ["\x1b[?2026honetwo\x1b[?2026l"]);
    }
}
