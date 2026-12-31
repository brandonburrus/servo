//! Checked stdout output for the admin commands.
//!
//! `print!` and `println!` panic when the reader closes the pipe first, which is
//! what `servo session ls --all | head -1` does: the reader has its line and
//! exits. A closed pipe is not a failure of the command, so it ends output
//! quietly with the exit code the command meant to return. Any other write
//! failure is a real error and comes back as a `Fail`.

use std::io::{self, Write};

use crate::args::Fail;

pub(crate) struct Out<W: Write = io::Stdout> {
    inner: W,
    closed: bool,
}

impl Out<io::Stdout> {
    pub(crate) fn stdout() -> Self {
        Self::new(io::stdout())
    }
}

/// What a command says when it could not write its output, for one that writes through an
/// [`Out`], which keeps a closed pipe to itself.
pub(crate) fn unwritten(error: io::Error) -> Fail {
    Fail::new(
        format!("the output could not be written: {error}"),
        "redirect stdout to a file or pipe",
    )
}

impl<W: Write> Out<W> {
    pub(crate) fn new(inner: W) -> Self {
        Self {
            inner,
            closed: false,
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed
    }

    pub(crate) fn text(&mut self, text: impl AsRef<str>) -> Result<(), Fail> {
        self.put(text.as_ref().as_bytes())?;
        self.end()
    }

    pub(crate) fn line(&mut self, text: impl AsRef<str>) -> Result<(), Fail> {
        self.put(text.as_ref().as_bytes())?;
        self.put(b"\n")?;
        self.end()
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), Fail> {
        if self.closed {
            return Ok(());
        }
        match self.inner.write_all(bytes) {
            Ok(()) => Ok(()),
            Err(error) => self.fail(error),
        }
    }

    fn end(&mut self) -> Result<(), Fail> {
        if self.closed {
            return Ok(());
        }
        match self.inner.flush() {
            Ok(()) => Ok(()),
            Err(error) => self.fail(error),
        }
    }

    fn fail(&mut self, error: io::Error) -> Result<(), Fail> {
        if error.kind() == io::ErrorKind::BrokenPipe {
            self.closed = true;
            Ok(())
        } else {
            Err(Fail::new(
                format!("the output could not be written: {error}"),
                "redirect stdout to a file or pipe",
            ))
        }
    }
}

impl<W: Write> Write for Out<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.closed {
            return Ok(buf.len());
        }
        match self.inner.write(buf) {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                self.closed = true;
                Ok(buf.len())
            }
            other => other,
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        match self.inner.flush() {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                self.closed = true;
                Ok(())
            }
            other => other,
        }
    }
}

/// Write one line to stdout without holding an `Out` across calls, for
/// callbacks that must be `Fn + Sync`.
pub(crate) fn line(text: impl AsRef<str>) -> Result<(), Fail> {
    let mut out = Out::stdout();
    out.line(text)
}

#[cfg(test)]
mod tests;
