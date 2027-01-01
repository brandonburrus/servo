//! The way in and out of a command's own network, which holds nothing but itself.
//!
//! Servo listens on a socket file that the view shows. A helper, which is this program itself,
//! runs beside the command: what connects to one of its ports is carried over that file to
//! Servo, which takes it to the broker or to a port that the owner listed. For a job that may
//! listen, the helper keeps connections waiting in the other direction. Servo is the one that
//! listens on the computer, and only on its loopback address, whatever the job listens on.
//!
//! A command can use the file as well as the helper can. It gets no further by that, since
//! Servo decides about each connection.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead as _, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as URL64;
use servo_agent_plugin_sdk::{Error, Result};

/// The first argument that makes this program the helper.
const HELPER: &str = "__sandbox-door";

/// The arguments before those of the helper.
#[cfg(not(test))]
const AS_HELPER: [&str; 1] = [HELPER];
/// A test program takes the name of a test first, which then is the helper.
#[cfg(test)]
const AS_HELPER: [&str; 5] = [
    "--exact",
    "--nocapture",
    "linux::door::tests::the_helper",
    "--",
    HELPER,
];

/// Whether this program would be the helper if it was started as one.
static CAN_HELP: AtomicBool = AtomicBool::new(cfg!(test));

/// What the helper says when a command can connect.
const READY: &str = "ready";

/// Where a view shows the folder of the socket, and this program.
pub(super) const SHOWN: &str = "/run/servo-door";
const PROGRAM: &str = "/run/servo-program";
const SOCKET: &str = "door";

const LOOPBACK: [IpAddr; 2] = [
    IpAddr::V4(Ipv4Addr::LOCALHOST),
    IpAddr::V6(Ipv6Addr::LOCALHOST),
];

/// What a connection to the socket is for, as its first byte.
const STAYS: u8 = b's';
const OUT: u8 = b'o';
const IN: u8 = b'i';

/// The connections that the helper keeps waiting for ones from outside.
const WAITING: usize = 4;

/// The connections of one command at a time.
const MOST: usize = 256;

/// How long one from outside waits for one of the helper's.
const PATIENCE: Duration = Duration::from_secs(5);

/// What a command may reach on this computer, and be reached at.
#[derive(Clone, Debug, Default)]
pub(super) struct Ports {
    /// Carried from the command to the same port of the computer.
    pub(super) out: Vec<u16>,
    /// Carried from the computer to the same port of the command.
    pub(super) into: Vec<u16>,
}

impl Ports {
    pub(super) fn is_empty(&self) -> bool {
        self.out.is_empty() && self.into.is_empty()
    }
}

/// Servo's side, open for as long as the command's child is held.
#[derive(Debug)]
pub(super) struct Door {
    state: Arc<State>,
    folder: PathBuf,
    into: Vec<(IpAddr, u16)>,
}

#[derive(Debug, Default)]
struct State {
    closed: AtomicBool,
    out: Vec<u16>,
    into: Vec<u16>,
    /// The helper's connections that wait for one from outside.
    waiting: Mutex<VecDeque<UnixStream>>,
    came: Condvar,
    /// The one whose end tells the helper to stop.
    stays: Mutex<Vec<UnixStream>>,
    active: AtomicUsize,
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Process(format!("could not open the sandbox's network: {error}"))
}

impl Door {
    /// Open one for `ports`. A port that cannot be listened on is an error.
    pub(super) fn open(ports: &Ports) -> Result<Self> {
        if !CAN_HELP.load(Ordering::Relaxed) {
            return Err(failed(
                "this program cannot open a port of the sandbox, because it does not call \
                 servo_agent_plugin_sandbox::enter() when it starts",
            ));
        }
        let mut name = [0_u8; 9];
        getrandom::fill(&mut name).map_err(failed)?;
        // Short, since the name of a socket can have only 107 bytes.
        // No view shows the `/tmp` of the system.
        let folder = PathBuf::from(format!("/tmp/servo-door-{}", URL64.encode(name)));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&folder)
            .map_err(failed)?;
        let mut door = Self {
            state: Arc::new(State {
                out: ports.out.clone(),
                into: ports.into.clone(),
                ..State::default()
            }),
            folder,
            into: Vec::new(),
        };
        let listener = UnixListener::bind(door.folder.join(SOCKET)).map_err(failed)?;
        let mut outside = Vec::new();
        for port in &ports.into {
            for address in LOOPBACK {
                match TcpListener::bind((address, *port)) {
                    Ok(listener) => {
                        door.into.push((address, *port));
                        outside.push((*port, listener));
                    }
                    // A computer can be without IPv6.
                    Err(error)
                        if address.is_ipv6() && error.kind() != std::io::ErrorKind::AddrInUse => {}
                    Err(error) => {
                        return Err(Error::Invalid(format!(
                            "port {port} cannot be listened on: {error}"
                        )));
                    }
                }
            }
        }
        let state = Arc::clone(&door.state);
        started(move || {
            for stream in listener.incoming() {
                if state.closed.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                state.with_a_place(move |state| state.serve(stream));
            }
        })?;
        for (port, listener) in outside {
            let state = Arc::clone(&door.state);
            started(move || {
                for stream in listener.incoming() {
                    if state.closed.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    state.with_a_place(move |state| state.let_in(stream, port));
                }
            })?;
        }
        Ok(door)
    }

    /// The arguments with which bubblewrap shows the way to it, and this program.
    pub(super) fn shown(&self, program: &Path) -> [OsString; 6] {
        [
            "--ro-bind".into(),
            self.folder.clone().into_os_string(),
            SHOWN.into(),
            "--ro-bind".into(),
            program.into(),
            PROGRAM.into(),
        ]
    }

    /// The program and first arguments that start `program` with the helper beside it.
    pub(super) fn before(&self, program: String) -> Vec<String> {
        let named = |ports: &[u16]| {
            let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
            ports.join(",")
        };
        let mut args = vec![PROGRAM.to_owned()];
        args.extend(AS_HELPER.map(str::to_owned));
        args.push("start".to_owned());
        args.extend([named(&self.state.out), named(&self.state.into), program]);
        args
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.state.closed.store(true, Ordering::SeqCst);
        // Each loop looks once more, and ends.
        let _ = UnixStream::connect(self.folder.join(SOCKET));
        for place in &self.into {
            let _ = TcpStream::connect(place);
        }
        locked(&self.state.stays).clear();
        locked(&self.state.waiting).clear();
        self.state.came.notify_all();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl State {
    /// Do `what` on a thread of its own, unless the command has too many already.
    fn with_a_place(self: &Arc<Self>, what: impl FnOnce(&Self) + Send + 'static) {
        if self.active.fetch_add(1, Ordering::SeqCst) >= MOST {
            self.active.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let state = Arc::clone(self);
        let begun = started(move || {
            what(&state);
            state.active.fetch_sub(1, Ordering::SeqCst);
        });
        if begun.is_err() {
            self.active.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Answer one connection from the command's side.
    fn serve(&self, mut stream: UnixStream) {
        let mut head = [0; 3];
        let _ = stream.set_read_timeout(Some(PATIENCE));
        if stream.read_exact(&mut head).is_err() || stream.set_read_timeout(None).is_err() {
            return;
        }
        let port = u16::from_be_bytes([head[1], head[2]]);
        match head[0] {
            STAYS => keep(&self.stays, stream, 1),
            IN if !self.into.is_empty() => {
                keep(&self.waiting, stream, WAITING * 2);
                self.came.notify_one();
            }
            OUT if self.out.contains(&port) => {
                let place = LOOPBACK
                    .into_iter()
                    .find_map(|address| TcpStream::connect((address, port)).ok());
                if let Some(place) = place {
                    self.join(place, stream);
                }
            }
            _ => {}
        }
        if self.closed.load(Ordering::SeqCst) {
            locked(&self.stays).clear();
            locked(&self.waiting).clear();
        }
    }

    /// Take a connection from outside to the command's `port`.
    fn let_in(&self, stream: TcpStream, port: u16) {
        let waiting = locked(&self.waiting);
        let (mut waiting, _) = self
            .came
            .wait_timeout_while(waiting, PATIENCE, |waiting| {
                waiting.is_empty() && !self.closed.load(Ordering::SeqCst)
            })
            .unwrap_or_else(PoisonError::into_inner);
        let Some(mut inside) = waiting.pop_front() else {
            return;
        };
        drop(waiting);
        if inside.write_all(&port.to_be_bytes()).is_ok() {
            self.join(stream, inside);
        }
    }

    /// Carry between both until they end, or the door is closed.
    fn join(&self, outside: TcpStream, inside: UnixStream) {
        carry(outside, inside, || self.closed.load(Ordering::SeqCst));
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keep `stream` in `place`, which has room for `most`.
fn keep<T>(place: &Mutex<T>, stream: UnixStream, most: usize)
where
    T: Extend<UnixStream>,
    for<'a> &'a T: IntoIterator<Item = &'a UnixStream>,
{
    let mut place = locked(place);
    if place.into_iter().count() < most {
        place.extend([stream]);
    }
}

fn started(what: impl FnOnce() + Send + 'static) -> Result<()> {
    let thread = thread::Builder::new().name("servo-sandbox-door".to_owned());
    thread.spawn(what).map(drop).map_err(failed)
}

/// A stream whose directions can be ended one by one.
trait Ends: Read + Write + Send + Sized + 'static {
    fn again(&self) -> std::io::Result<Self>;
    fn end(&self, which: Shutdown);
    /// How long a read waits before `carry` looks whether to go on.
    fn look_up_after(&self, time: Duration) -> std::io::Result<()>;
}

macro_rules! ends {
    ($($stream:ty),*) => {$(
        impl Ends for $stream {
            fn again(&self) -> std::io::Result<Self> {
                self.try_clone()
            }

            fn end(&self, which: Shutdown) {
                let _ = self.shutdown(which);
            }

            fn look_up_after(&self, time: Duration) -> std::io::Result<()> {
                self.set_read_timeout(Some(time))
            }
        }
    )*};
}
ends!(TcpStream, UnixStream);

/// Copy between `one` and `other` in both directions until both have ended, or `is_over`.
fn carry<A: Ends, B: Ends>(one: A, other: B, is_over: impl Fn() -> bool + Sync) {
    let (Ok(one_again), Ok(other_again)) = (one.again(), other.again()) else {
        return;
    };
    thread::scope(|scope| {
        scope.spawn(|| copy(one_again, other_again, &is_over));
        copy(other, one, &is_over);
    });
}

fn copy(mut from: impl Ends, mut to: impl Ends, is_over: &dyn Fn() -> bool) {
    let mut bytes = vec![0; 32 * 1024];
    let ready = from.look_up_after(Duration::from_millis(500));
    while ready.is_ok() {
        match from.read(&mut bytes) {
            Ok(0) => break,
            Ok(read) => {
                if to.write_all(&bytes[..read]).is_err() {
                    // Nobody reads any more, so the other side need not write.
                    from.end(Shutdown::Read);
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                if is_over() {
                    from.end(Shutdown::Both);
                    break;
                }
            }
            Err(_) => break,
        }
    }
    to.end(Shutdown::Write);
}

/// Be the helper, when this program was started as one. Anything else returns at once.
///
/// It takes three steps. The first starts the second and becomes the command, so that the
/// command has the first's place and streams. The second starts the third and ends, so that the
/// command has no child that it did not start.
pub(crate) fn enter() {
    let mut args = std::env::args_os().skip(1).skip_while(|arg| {
        // A test has arguments of its own before.
        cfg!(test) && arg != HELPER
    });
    if args.next().is_none_or(|arg| arg != HELPER) {
        CAN_HELP.store(true, Ordering::Relaxed);
        return;
    }
    let mut next = || args.next().and_then(|arg| arg.into_string().ok());
    let (step, out, into) = (next(), next(), next());
    let (Some(step), Some(out), Some(into)) = (step, out, into) else {
        refuse("it was started without its arguments");
    };
    let again = |step: &str| {
        let mut command = Command::new(PROGRAM);
        command.args(AS_HELPER).args([step, &out, &into]);
        command.stdin(Stdio::null()).stderr(Stdio::null());
        command
    };
    match step.as_str() {
        "start" => {
            let ready = again("leave").stdout(Stdio::null()).status();
            if !ready.is_ok_and(|status| status.success()) {
                refuse("its network did not open");
            }
            let Some(program) = args.next() else {
                refuse("it was started without a command");
            };
            let error = Command::new(&program).args(args).exec();
            eprintln!("{}: {error}", program.to_string_lossy());
            std::process::exit(127);
        }
        "leave" => {
            // Not of the command's group, whose signals are the command's.
            let carrying = again("carry")
                .stdout(Stdio::piped())
                .process_group(0)
                .spawn();
            let said = carrying.ok().and_then(|mut child| child.stdout.take());
            let ready = said.is_some_and(|said| {
                let mut lines = BufReader::new(said).lines();
                lines.any(|line| line.is_ok_and(|line| line == READY))
            });
            std::process::exit(i32::from(!ready));
        }
        _ => {
            let ports = |text: &str| {
                text.split(',')
                    .filter_map(|port| port.parse().ok())
                    .collect()
            };
            let done = carry_all(ports(&out), !into.is_empty());
            std::process::exit(i32::from(done.is_err()));
        }
    }
}

fn refuse(why: &str) -> ! {
    eprintln!("the sandbox did not start the command: {why}");
    std::process::exit(126);
}

/// Connect to Servo's side for `what`.
fn to_servo(what: u8, port: u16) -> std::io::Result<UnixStream> {
    let mut stream = UnixStream::connect(Path::new(SHOWN).join(SOCKET))?;
    let port = port.to_be_bytes();
    stream.write_all(&[what, port[0], port[1]])?;
    Ok(stream)
}

/// Carry connections until Servo's side ends.
fn carry_all(out: Vec<u16>, is_reached: bool) -> std::io::Result<()> {
    let mut stays = to_servo(STAYS, 0)?;
    for port in out {
        for address in LOOPBACK {
            let listener = match TcpListener::bind((address, port)) {
                Ok(listener) => listener,
                Err(_) if address.is_ipv6() => continue,
                Err(error) => return Err(error),
            };
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    thread::spawn(move || {
                        if let Ok(outside) = to_servo(OUT, port) {
                            carry(stream, outside, || false);
                        }
                    });
                }
            });
        }
    }
    if is_reached {
        for _ in 0..WAITING {
            thread::spawn(|| {
                while let Ok(mut outside) = to_servo(IN, 0) {
                    let mut port = [0; 2];
                    if outside.read_exact(&mut port).is_err() {
                        thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    thread::spawn(move || {
                        let port = u16::from_be_bytes(port);
                        let inside = LOOPBACK
                            .into_iter()
                            .find_map(|address| TcpStream::connect((address, port)).ok());
                        if let Some(inside) = inside {
                            carry(inside, outside, || false);
                        }
                    });
                }
            });
        }
    }
    let mut stdout = std::io::stdout();
    writeln!(stdout, "{READY}")?;
    stdout.flush()?;
    // Nothing comes. It ends when Servo's side does.
    let _ = stays.read(&mut [0]);
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Not a test: the tests of the executor start this program as the helper with it.
    #[test]
    fn the_helper() {
        super::enter();
    }
}
