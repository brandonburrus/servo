//! Reading a line where the parser cannot take Servo down.
//!
//! The parser recurses, and running out of stack ends the process. So a line that
//! is too long or nests too deeply is turned away before it is parsed, and the
//! rest is parsed on a thread of its own with more stack than a line that short
//! can use. That thread outlives a short line, because making one for each would
//! take longer than reading does.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use servo_agent_sdk::Command;

use super::examine::Surroundings;
use super::line::Reading;
use super::walk::Walker;

/// The longest line that is read, in bytes.
const LONGEST: usize = 64 * 1024;
/// How deeply a line may nest by a quick count.
const DEEPEST: usize = 200;
/// The longest line whose thread is kept for the next one.
const SHORT: usize = 4 * 1024;
/// More than [`LONGEST`] bytes can make the parser use, since nesting can be
/// hidden from the quick count. It is only reserved: what is not used costs
/// nothing.
const STACK: usize = 512 * 1024 * 1024;
/// A debug build on a busy machine is many times slower, and the tests of one
/// process share the thread.
const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 1 });

static READER: Mutex<Reader> = Mutex::new(Reader::new(STACK, LIMIT));

/// What the thread is given, which cannot borrow.
pub(crate) struct Setting {
    pub(crate) dir: PathBuf,
    pub(crate) home: Option<String>,
    pub(crate) hosted: Arc<BTreeMap<String, Arc<dyn Command>>>,
}

impl Setting {
    fn of(around: &Surroundings) -> Self {
        Self {
            dir: around.dir.clone(),
            home: around
                .home
                .as_ref()
                .and_then(|home| home.to_str())
                .map(str::to_owned),
            hosted: Arc::clone(&around.hosted),
        }
    }
}

/// Read a line as bash would.
pub(crate) fn read_line(line: &str, around: &Surroundings) -> Reading {
    if let Some(why) = refused(line) {
        return unreadable(why);
    }
    let line = line.to_owned();
    let setting = Setting::of(around);
    read(line.len(), move || Walker::read_line(&line, &setting))
}

/// Read one command whose words are already known.
pub(crate) fn read_command(argv: &[String], around: &Surroundings) -> Reading {
    let length = argv.iter().map(String::len).sum::<usize>();
    if length > LONGEST {
        return unreadable("it is too long");
    }
    if let Some(why) = argv.iter().find_map(|word| refused(word)) {
        return unreadable(why);
    }
    let argv = argv.to_vec();
    let setting = Setting::of(around);
    read(length, move || Walker::read_command(&argv, &setting))
}

/// Read text of `length` bytes on the thread.
fn read(length: usize, job: impl FnOnce() -> Reading + Send + 'static) -> Reading {
    let mut reader = READER.lock().unwrap_or_else(PoisonError::into_inner);
    let reading = reader.run(job).unwrap_or_else(unreadable);
    if length > SHORT {
        reader.end();
    }
    reading
}

fn unreadable(why: &str) -> Reading {
    Reading {
        unreadable: Some(why.to_owned()),
        ..Reading::default()
    }
}

/// Why `text` is not even parsed.
fn refused(text: &str) -> Option<&'static str> {
    if text.len() > LONGEST {
        return Some("it is too long");
    }
    // Bash gives the first two a meaning of its own inside a word, and cannot be
    // given the third.
    if text.contains(['\u{1}', '\u{7f}', '\0']) {
        return Some("it holds control characters");
    }
    let mut depth = 0_usize;
    for byte in text.bytes() {
        match byte {
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth > DEEPEST {
            return Some("it nests too deeply");
        }
    }
    None
}

type Job = Box<dyn FnOnce() + Send>;

/// Runs one job at a time on a thread with a large stack.
struct Reader {
    stack: usize,
    limit: Duration,
    thread: Option<Sender<Job>>,
    /// Disconnects when a job that ran over its limit ends. A thread cannot be
    /// stopped, and starting another beside it would let lines pile them up.
    overdue: Option<Receiver<()>>,
}

impl Reader {
    const fn new(stack: usize, limit: Duration) -> Self {
        Self {
            stack,
            limit,
            thread: None,
            overdue: None,
        }
    }

    /// What `job` comes to, or why it came to nothing.
    fn run<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, &'static str> {
        if let Some(ended) = &self.overdue {
            if ended.try_recv() == Err(TryRecvError::Empty) {
                return Err("an earlier line is still being read");
            }
            self.overdue = None;
        }
        let (answer, answered) = channel();
        let (running, ended) = channel();
        let job: Job = Box::new(move || {
            let _running = running;
            // A receiver that gave up is why this can fail, and it has answered.
            let _ = answer.send(catch_unwind(AssertUnwindSafe(job)).ok());
        });
        self.thread()?
            .send(job)
            .map_err(|_| "it could not be read")?;
        match answered.recv_timeout(self.limit) {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) | Err(RecvTimeoutError::Disconnected) => Err("reading it failed"),
            Err(RecvTimeoutError::Timeout) => {
                self.overdue = Some(ended);
                Err("it takes too long to read")
            }
        }
    }

    /// Let the thread go. It holds on to every page of its stack that was used, and
    /// a hostile line can make that hundreds of megabytes.
    fn end(&mut self) {
        self.thread = None;
    }

    fn thread(&mut self) -> Result<&Sender<Job>, &'static str> {
        if self.thread.is_none() {
            let (jobs, waiting) = channel::<Job>();
            std::thread::Builder::new()
                .name("permission-reader".to_owned())
                .stack_size(self.stack)
                .spawn(move || waiting.into_iter().for_each(|job| job()))
                .map_err(|_| "there is no room to read it")?;
            self.thread = Some(jobs);
        }
        self.thread.as_ref().ok_or("there is no room to read it")
    }
}

#[cfg(test)]
mod tests;
