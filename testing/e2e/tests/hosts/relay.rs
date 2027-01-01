//! What a terminal and a host say to each other, overheard.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::protocol::connection::Call;

use super::*;

/// Stands where the socket of a host was, and passes on what is said there.
///
/// Whoever connected before goes on without it. A terminal talks only to the process that the
/// file of the host names, so the file names this one until the host writes it again.
pub(crate) struct Relay {
    heard: Arc<Mutex<Heard>>,
    _file: HostFile,
}

#[derive(Default)]
struct Heard {
    /// Each line the terminals said.
    asked: Vec<String>,
    /// How many bytes the host said.
    answered: usize,
}

impl Relay {
    /// `host` has no terminal, and so nothing to write in its file until one comes.
    pub(crate) fn before(home: &Home) -> Self {
        eventually("nobody shows it", || home.host().surfaces == 0);
        let mut host = home.host();
        let behind = host.socket.with_extension("behind");
        std::fs::rename(&host.socket, &behind).expect("the socket moves");
        let listener = UnixListener::bind(&host.socket).expect("it takes its place");
        let heard = Arc::<Mutex<Heard>>::default();
        std::thread::spawn({
            let heard = Arc::clone(&heard);
            move || {
                for terminal in listener.incoming() {
                    let host = UnixStream::connect(&behind).expect("the host is there");
                    pass_on(terminal.expect("a terminal"), host, &heard);
                }
            }
        });
        host.pid = std::process::id();
        let file = HostFiles::new(&home.servo()).publish(&host);
        Self {
            heard,
            _file: file.expect("it is published"),
        }
    }

    /// How many times the method of `C` was called.
    pub(crate) fn calls<C: Call>(&self) -> usize {
        let method = format!("\"method\":\"{}\"", C::METHOD);
        let heard = self.heard.lock().expect("not poisoned");
        let calls = heard.asked.iter().filter(|line| line.contains(&method));
        calls.count()
    }

    /// How many bytes the host said so far.
    pub(crate) fn answered(&self) -> usize {
        self.heard.lock().expect("not poisoned").answered
    }
}

fn pass_on(terminal: UnixStream, host: UnixStream, heard: &Arc<Mutex<Heard>>) {
    let way = |from: &UnixStream, to: &UnixStream, keep: fn(&mut Heard, String)| {
        let from = BufReader::new(from.try_clone().expect("another end"));
        let mut to = to.try_clone().expect("another end");
        let heard = Arc::clone(heard);
        std::thread::spawn(move || {
            for line in from.lines() {
                let Ok(line) = line else { break };
                if writeln!(to, "{line}").is_err() {
                    break;
                }
                keep(&mut heard.lock().expect("not poisoned"), line);
            }
            let _ = to.shutdown(std::net::Shutdown::Write);
        });
    };
    way(&terminal, &host, |heard, line| heard.asked.push(line));
    way(&host, &terminal, |heard, line| heard.answered += line.len());
}
