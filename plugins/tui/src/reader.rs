//! The thread that reads the terminal, which stops for whoever the terminal is given to.
//!
//! crossterm's own stream leaves a thread blocked on the terminal whenever nothing is typed,
//! and nobody can tell it to let go: an editor that is started then loses its first key to it.
//! This one looks for [`LOOK`] at a time, and between two looks it can be told to wait.
//!
//! What is typed reaches the surface a moment later than it can be read. So that no key which
//! was there before a box passes for an answer to it, the thread says when it found nothing
//! left ([`Reader::is_through`]), and an empty channel alone says nothing.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::task::{Poll, ready};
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
pub(crate) struct Reader {
    asks: mpsc::Sender<Wait>,
    through: Arc<AtomicBool>,
}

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
        let through = Arc::new(AtomicBool::new(false));
        let says = Arc::clone(&through);
        let started = std::thread::Builder::new()
            .name("terminal".to_owned())
            .spawn(move || read(look, &asked, &sender, &says));
        if let Err(error) = started {
            let _ = failed.send(Err(error));
        }
        let events = futures::stream::poll_fn(move |cx| {
            loop {
                match ready!(events.poll_recv(cx)) {
                    Some(Ok(None)) => {}
                    Some(Ok(Some(event))) => return Poll::Ready(Some(Ok(event))),
                    Some(Err(error)) => return Poll::Ready(Some(Err(error))),
                    None => return Poll::Ready(None),
                }
            }
        });
        (Self { asks, through }, events.boxed())
    }

    /// Whether the last look found nothing that was typed. Whoever waits for the events is
    /// woken when that becomes so.
    pub(crate) fn is_through(&self) -> bool {
        self.through.load(Ordering::SeqCst)
    }

    /// Have the thread wait, and answer once it does. What it has read by then is still
    /// handed over.
    pub(crate) fn pause(&self) -> impl Future<Output = Paused> + use<> {
        let (waits, waiting) = oneshot::channel();
        let (go, until) = mpsc::channel();
        let told = self.asks.send(Wait { waits, until }).is_ok();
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
    events: &tokio_mpsc::UnboundedSender<io::Result<Option<Event>>>,
    through: &AtomicBool,
) {
    loop {
        match asked.try_recv() {
            Ok(Wait { waits, until }) => {
                through.store(false, Ordering::SeqCst);
                let _ = waits.send(());
                // Nothing is ever sent: it ends as the other end goes.
                let _ = until.recv();
                continue;
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        // What is there already is read before anything is waited for.
        let waits = through.load(Ordering::SeqCst);
        let sent = match look(if waits { LOOK } else { Duration::ZERO }) {
            Ok(Some(event)) => {
                through.store(false, Ordering::SeqCst);
                events.send(Ok(Some(event)))
            }
            Ok(None) if waits => continue,
            Ok(None) => {
                through.store(true, Ordering::SeqCst);
                events.send(Ok(None))
            }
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
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// A key that was typed before anybody looked is not taken for one typed since.
    #[tokio::test]
    async fn it_is_through_once_a_look_finds_nothing() {
        let (typed, keys) = mpsc::channel();
        let (reader, mut events) = Reader::over(move |_| match keys.recv() {
            Err(mpsc::RecvError) => Err(io::ErrorKind::BrokenPipe.into()),
            Ok(came) => Ok(came),
        });
        let mut next = looked_at(&mut events);
        assert!(next.is_pending() && !reader.is_through(), "nobody looked");

        for key in ["one", "two"] {
            typed
                .send(Some(Event::Paste(key.to_owned())))
                .expect("it reads");
            let came = events.next().await.expect("it goes on").expect("it reads");
            assert_eq!(came, Event::Paste(key.to_owned()));
            assert!(!reader.is_through(), "there can be more");
        }

        let through = futures::future::poll_fn(|cx| {
            assert!(
                events.poll_next_unpin(cx).is_pending(),
                "nothing is handed over"
            );
            match reader.is_through() {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        });
        typed.send(None).expect("it reads");
        tokio::time::timeout(Duration::from_secs(10), through)
            .await
            .expect("whoever waits is woken");
        next = looked_at(&mut events);
        assert!(next.is_pending());
    }

    fn looked_at(events: &mut Events) -> Poll<Option<io::Result<Event>>> {
        events.poll_next_unpin(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    }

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
