//! The surface's own timings, written where a benchmark can read them.
//!
//! The TUI owns the screen, so nothing may be printed while it is up: a log line
//! on stderr would land in the middle of the transcript. The timings therefore go
//! to a file named by `SERVO_TUI_TRACE`, and only when that names one — a run
//! without it records nothing and pays for one no-op event per frame.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::writer::BoxMakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The variable that says where the timings go.
pub(crate) const TRACE: &str = "SERVO_TUI_TRACE";

/// The target this surface's frames are written under.
pub(crate) const TARGET: &str = "servo_agent_tui";

/// Send this run's timings to the file the environment names, if it names one.
///
/// A subscriber that is already installed is left alone: a harness that installed
/// one is reading these events too, and a second would silence the first.
pub(crate) fn install() {
    if let Some(path) = std::env::var_os(TRACE) {
        install_at(Path::new(&path));
    }
}

/// Send this run's timings to `path`.
fn install_at(path: &Path) {
    let Ok(file) = OpenOptions::new().create(true).append(true).open(path) else {
        // A trace nobody can write is not a reason to refuse to open the surface.
        return;
    };
    let writer = BoxMakeWriter::new(Shared(Arc::new(Mutex::new(file))));
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_target(false)
        .without_time()
        .with_filter(frames());
    let _ = tracing_subscriber::registry().with(layer).try_init();
}

/// Only this surface's frames, whatever else is logging at debug.
///
/// The level is set on the subscriber and not on the file, so every crate that
/// logs at debug — hyper-util's poll timings, a client's retries — would land in
/// the trace between the frames and be read as frames. The target is the filter
/// for that, and `with_target(false)` only keeps the name off the line.
fn frames() -> Targets {
    Targets::new().with_target(TARGET, tracing::Level::DEBUG)
}

/// One file behind a lock, because a `MakeWriter` hands out a writer per event and
/// every one of them has to land in the same file.
struct Shared(Arc<Mutex<File>>);

impl<'a> MakeWriter<'a> for Shared {
    type Writer = Shared;

    fn make_writer(&'a self) -> Self::Writer {
        Shared(Arc::clone(&self.0))
    }
}

/// A trace that cannot be written is dropped, not reported.
///
/// This is the terminal's stderr, and the terminal is an alternate screen: a
/// handled failure would paint the error over the surface it is measuring. The
/// benchmark reads an incomplete file of frames rather than a corrupted screen,
/// and `--trace` is a measurement tool whose own failure is not a session's.
impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .write(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = self
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .flush();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
