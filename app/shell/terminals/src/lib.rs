//! The owner's own shells, for the terminals of the app. Servo is told nothing of them, and they are in no sandbox
//! ([ADR-0136](../../../../spec/adr/0136-terminals-in-the-mac-app-are-the-owners.md)).

mod name;
mod start;

use portable_pty::{ChildKiller, MasterPty, PtySize, native_pty_system};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

/// What a terminal says, in this order: what it shows and what runs in it, and once that it is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// What its programs wrote. The next comes once this was [taken](Terminal::taken).
    Shows(Vec<u8>),
    /// The command that has the terminal, in a few words, or that the shell itself has it.
    Runs(Option<String>),
    /// The shell ended.
    Over,
}

pub struct Open {
    /// The program, such as `/bin/zsh`.
    pub shell: String,
    pub folder: PathBuf,
    pub size: Size,
    /// Where the files go that have a shell mark its commands. Without them it does not.
    pub marks: PathBuf,
}

#[derive(Debug, Clone, Copy)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

impl From<Size> for PtySize {
    fn from(it: Size) -> Self {
        Self {
            rows: it.rows.max(1),
            cols: it.columns.max(1),
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

/// So much waits for the page at most. A program that writes more waits too, so `Control-C` still reaches it soon.
const MOST_WAITING: usize = 256 * 1024;
/// How often it is looked at what runs.
const LOOKS: Duration = Duration::from_millis(700);
/// How long the end of what was written can take to come once the shell has ended. What it left running can hold the
/// terminal open for longer.
const ENDING: Duration = Duration::from_millis(200);

#[derive(Default)]
struct Flow {
    waiting: Vec<u8>,
    /// Whether the page has something that it did not take yet.
    is_out: bool,
    /// Whether nothing more can be read.
    is_dry: bool,
    ended: Option<Instant>,
    /// Whether the app is done with it, so that nobody hears what it still says.
    is_closed: bool,
}

#[derive(Default)]
struct Shared {
    flow: Mutex<Flow>,
    turned: Condvar,
}

impl Shared {
    fn flow(&self) -> MutexGuard<'_, Flow> {
        self.flow.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn change(&self, how: impl FnOnce(&mut Flow)) {
        how(&mut self.flow());
        self.turned.notify_all();
    }
}

type Master = Arc<Mutex<Box<dyn MasterPty + Send>>>;

/// A shell with a terminal of its own. It is hung up when this goes.
pub struct Terminal {
    master: Master,
    typed: mpsc::Sender<Vec<u8>>,
    shell: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    shared: Arc<Shared>,
}

impl Terminal {
    /// # Errors
    ///
    /// When the folder is gone, or the shell can't be started.
    pub fn open(open: &Open, heard: impl Fn(Said) + Send + 'static) -> io::Result<Self> {
        if !open.folder.is_dir() {
            let why = format!("{} is not there any more", open.folder.display());
            return Err(io::Error::new(io::ErrorKind::NotFound, why));
        }
        let pair = native_pty_system()
            .openpty(open.size.into())
            .map_err(io::Error::other)?;
        let mut child = pair
            .slave
            .spawn_command(start::command(open))
            .map_err(io::Error::other)?;
        drop(pair.slave);
        let mut output = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let mut input = pair.master.take_writer().map_err(io::Error::other)?;
        let shell = child.clone_killer();
        let own = child.process_id();
        let master: Master = Arc::new(Mutex::new(pair.master));
        let shared = Arc::new(Shared::default());

        // A program that does not read would hold up whoever writes, so that waits on its own.
        let (typed, keys) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            for it in keys {
                if input.write_all(&it).and_then(|()| input.flush()).is_err() {
                    break;
                }
            }
        });
        let own_shared = shared.clone();
        thread::spawn(move || {
            let mut part = vec![0; 64 * 1024];
            loop {
                match output.read(&mut part) {
                    Ok(n @ 1..) => {
                        let mut flow = own_shared.flow();
                        while flow.waiting.len() >= MOST_WAITING && !flow.is_closed {
                            flow = wait(&own_shared.turned, flow);
                        }
                        if !flow.is_closed {
                            flow.waiting.extend_from_slice(&part[..n]);
                        }
                        drop(flow);
                        own_shared.turned.notify_all();
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    // Linux says that the shell is gone with an error.
                    Ok(0) | Err(_) => break,
                }
            }
            own_shared.change(|it| it.is_dry = true);
        });
        let own_shared = shared.clone();
        thread::spawn(move || {
            let _ = child.wait();
            own_shared.change(|it| it.ended = Some(Instant::now()));
        });
        let (own_shared, own_master) = (shared.clone(), master.clone());
        thread::spawn(move || tell(&own_shared, &own_master, own, &heard));
        Ok(Self {
            master,
            typed,
            shell: Mutex::new(shell),
            shared,
        })
    }

    /// Give it what the owner typed or pasted.
    pub fn write(&self, keys: &[u8]) {
        // Its shell may have ended a moment ago, and says so by itself.
        let _ = self.typed.send(keys.to_vec());
    }

    /// The page has shown what it was given, and can have more.
    pub fn taken(&self) {
        self.shared.change(|it| it.is_out = false);
    }

    pub fn resize(&self, size: Size) {
        let master = self.master.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = master.resize(size.into());
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.shared.change(|it| it.is_closed = true);
        // One that ended has no number any more, and another program of the owner's can have it now.
        if self.shared.flow().ended.is_some() {
            return;
        }
        // As when a window of Terminal is closed: the shell hears that, and tells what runs in it.
        let mut shell = self.shell.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = shell.kill();
    }
}

fn wait<'a>(turned: &Condvar, flow: MutexGuard<'a, Flow>) -> MutexGuard<'a, Flow> {
    turned.wait(flow).unwrap_or_else(PoisonError::into_inner)
}

/// Say what it shows, one part after the other, and what runs, until it is over.
fn tell(shared: &Shared, master: &Master, own: Option<u32>, heard: &impl Fn(Said)) {
    let mut looked = Instant::now();
    let mut ran: Option<u32> = None;
    loop {
        let mut flow = shared.flow();
        let part = loop {
            if flow.is_closed {
                return;
            }
            if !flow.is_out && !flow.waiting.is_empty() {
                flow.is_out = true;
                break Some(std::mem::take(&mut flow.waiting));
            }
            let has_all = flow.is_dry || flow.ended.is_some_and(|it| it.elapsed() > ENDING);
            if flow.ended.is_some() && has_all && flow.waiting.is_empty() {
                drop(flow);
                return heard(Said::Over);
            }
            if looked.elapsed() >= LOOKS {
                break None;
            }
            let rest = if flow.ended.is_some() {
                ENDING / 4
            } else {
                LOOKS.saturating_sub(looked.elapsed())
            };
            flow = shared
                .turned
                .wait_timeout(flow, rest)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        drop(flow);
        if let Some(part) = part {
            shared.turned.notify_all();
            heard(Said::Shows(part));
        }
        if looked.elapsed() < LOOKS {
            continue;
        }
        looked = Instant::now();
        let leader = master
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .process_group_leader();
        let now = leader
            .and_then(|it| u32::try_from(it).ok())
            .filter(|it| *it > 0 && Some(*it) != own);
        if now == ran {
            continue;
        }
        // It may have ended meanwhile, and the next look says what is there then.
        let name = now.and_then(name::of);
        if now.is_none() || name.is_some() {
            ran = now;
            heard(Said::Runs(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug, Clone, Default)]
    struct Counts(Arc<AtomicUsize>);
    impl ChildKiller for Counts {
        fn kill(&mut self) -> io::Result<()> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(self.clone())
        }
    }

    #[test]
    fn only_a_shell_that_still_runs_is_hung_up() {
        for (ended, signals) in [(None, 1), (Some(Instant::now()), 0)] {
            let size = Size {
                columns: 80,
                rows: 24,
            };
            let pair = native_pty_system().openpty(size.into()).unwrap();
            let shared = Arc::new(Shared::default());
            shared.change(|it| it.ended = ended);
            let hung_up = Counts::default();
            drop(Terminal {
                master: Arc::new(Mutex::new(pair.master)),
                typed: mpsc::channel().0,
                shell: Mutex::new(Box::new(hung_up.clone())),
                shared,
            });
            assert_eq!(hung_up.0.load(Ordering::Relaxed), signals);
        }
    }
}
