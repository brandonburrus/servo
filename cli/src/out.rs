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
mod tests {
    use super::*;

    struct Failing;

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::StorageFull, "no space"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn text_and_line_write_without_forcing_a_trailing_newline() {
        let mut out = Out::new(Vec::new());
        out.text("first").expect("written");
        out.line("second").expect("written");
        assert_eq!(out.inner, b"firstsecond\n");
        assert!(!out.is_closed());
    }

    #[test]
    fn a_closed_pipe_ends_output_quietly_and_stays_closed() {
        let (reader, writer) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        drop(reader);
        let mut out = Out::new(writer);
        out.line("first").expect("a closed pipe is not an error");
        assert!(out.is_closed());
        out.text("anything else")
            .expect("further output is skipped");
        out.line("more").expect("further output is skipped");
        assert!(out.is_closed());
        write!(out, "through the Write impl").expect("a closed pipe is not an error");
        out.flush().expect("a closed pipe is not an error");
    }

    #[test]
    fn another_write_failure_is_reported_with_a_hint() {
        let mut out = Out::new(Failing);
        let error = out.line("first").expect_err("a full disk is an error");
        assert!(error.message().contains("the output could not be written"));
        assert!(
            error
                .message()
                .contains("redirect stdout to a file or pipe")
        );
        assert!(!out.is_closed());
    }
}
