//! The thread that reads the terminal, which stops for whoever the terminal is given to.
//!
//! crossterm's own stream leaves a thread blocked on the terminal whenever nothing is typed,
//! and nobody can tell it to let go: an editor that is started then loses its first key to it.
//! This one looks for [`LOOK`] at a time, and between two looks it can be told to wait.

use std::io;
use std::sync::mpsc;
use std::time::Duration;

use crossterm::event::Event;
use futures::StreamExt;
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

use crate::terminal::Events;

/// How long one look at the terminal is, which is the longest that whoever is given it waits.
/// An event ends the look, so this delays no key.
const LOOK: Duration = Duration::from_millis(50);

/// Asks the thread to wait until the other end of `until` is dropped.
struct Wait {
    waits: oneshot::Sender<()>,
    until: mpsc::Receiver<()>,
}

/// The terminal is nobody's to read here until this is dropped.
pub(crate) struct Paused {
    _until: Option<mpsc::Sender<()>>,
}

/// A hold on the thread.
pub(crate) struct Reader(mpsc::Sender<Wait>);

impl Reader {
    /// Read the terminal from now on. The events are kept until they are asked for.
    pub(crate) fn start() -> (Self, Events) {
        Self::over(|time| match crossterm::event::poll(time)? {
            true => crossterm::event::read().map(Some),
            false => Ok(None),
        })
    }

    /// Read what `look` finds in the time that it is given.
    fn over(
        look: impl FnMut(Duration) -> io::Result<Option<Event>> + Send + 'static,
    ) -> (Self, Events) {
        let (asks, asked) = mpsc::channel();
        let (sender, mut events) = tokio_mpsc::unbounded_channel();
        let failed = sender.clone();
        let started = std::thread::Builder::new()
            .name("terminal".to_owned())
            .spawn(move || read(look, &asked, &sender));
        if let Err(error) = started {
            let _ = failed.send(Err(error));
        }
        let events = futures::stream::poll_fn(move |cx| events.poll_recv(cx));
        (Self(asks), events.boxed())
    }

    /// Have the thread wait, and answer once it does. What it has read by then is still
    /// handed over.
    pub(crate) fn pause(&self) -> impl Future<Output = Paused> + use<> {
        let (waits, waiting) = oneshot::channel();
        let (go, until) = mpsc::channel();
        let told = self.0.send(Wait { waits, until }).is_ok();
        async move {
            // One that is over reads nothing either.
            let _ = waiting.await;
            Paused {
                _until: told.then_some(go),
            }
        }
    }
}

fn read(
    mut look: impl FnMut(Duration) -> io::Result<Option<Event>>,
    asked: &mpsc::Receiver<Wait>,
    events: &tokio_mpsc::UnboundedSender<io::Result<Event>>,
) {
    loop {
        match asked.try_recv() {
            Ok(Wait { waits, until }) => {
                let _ = waits.send(());
                // Nothing is ever sent: it ends as the other end goes.
                let _ = until.recv();
                continue;
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let sent = match look(LOOK) {
            Ok(Some(event)) => events.send(Ok(event)),
            Ok(None) => continue,
            Err(error) => {
                let _ = events.send(Err(error));
                return;
            }
        };
        if sent.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Whoever has the terminal gets all that is typed, and what is typed after goes here.
    #[tokio::test]
    async fn nothing_is_read_while_the_terminal_is_somebody_elses() {
        let (typed, keys) = mpsc::channel();
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&looks);
        let (reader, mut events) = Reader::over(move |time| {
            counted.fetch_add(1, Ordering::SeqCst);
            match keys.recv_timeout(time) {
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
                came => Ok(came.ok()),
            }
        });
        typed
            .send(Event::Paste("one".to_owned()))
            .expect("it reads");
        let next = events.next().await.expect("it goes on").expect("it reads");
        assert_eq!(next, Event::Paste("one".to_owned()));

        let paused = reader.pause().await;
        let before = looks.load(Ordering::SeqCst);
        typed
            .send(Event::Paste("two".to_owned()))
            .expect("it is there");
        tokio::time::sleep(LOOK * 3).await;
        assert_eq!(looks.load(Ordering::SeqCst), before, "it lets go");

        drop(paused);
        let next = events.next().await.expect("it goes on").expect("it reads");
        assert_eq!(next, Event::Paste("two".to_owned()));
        drop(typed);
        assert!(events.next().await.expect("it says so").is_err());
        assert!(events.next().await.is_none());
        // There is nobody left to wait for.
        reader.pause().await;
    }
}
