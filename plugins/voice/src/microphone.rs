//! Listening to the machine's microphone.

#[cfg(any(target_os = "macos", test))]
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc::UnboundedReceiver;
#[cfg(any(target_os = "macos", test))]
use tokio::sync::mpsc::UnboundedSender;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

/// Why nothing can be heard.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Deaf {
    /// This machine has nothing to record with.
    NoMicrophone,
    /// Something that records is missing, or it failed.
    Failed(String),
}

/// A microphone that is on. Dropping it turns it off.
pub(crate) struct Open {
    /// Samples a second.
    pub(crate) rate: u32,
    /// Mono samples as they are heard. It ends when the microphone does.
    pub(crate) samples: UnboundedReceiver<Vec<i16>>,
    /// Keeps it on.
    pub(crate) on: Box<dyn Send>,
}

/// Where a microphone that reports its failures apart from its samples puts them, so that
/// a failure can end them.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone)]
struct Line(Arc<Mutex<Option<UnboundedSender<Vec<i16>>>>>);

#[cfg(any(target_os = "macos", test))]
impl Line {
    fn new(say: UnboundedSender<Vec<i16>>) -> Self {
        Self(Arc::new(Mutex::new(Some(say))))
    }

    fn send(&self, chunk: Vec<i16>) {
        if let Some(say) = &*self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            // Nobody listens any more: the microphone is about to be turned off.
            let _ = say.send(chunk);
        }
    }

    /// End the samples.
    fn cut(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

/// Something to listen with.
pub(crate) trait Microphone: Send + Sync {
    /// Turn it on.
    fn open(&self) -> Result<Open, Deaf>;
}

/// The microphone the system records from by default.
pub(crate) struct Default;

impl Microphone for Default {
    fn open(&self) -> Result<Open, Deaf> {
        #[cfg(target_os = "macos")]
        return macos::open();
        #[cfg(target_os = "linux")]
        return linux::open(std::env::var_os("PATH").as_deref());
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        return Err(Deaf::NoMicrophone);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_line_that_is_cut_ends_the_samples_after_what_was_sent() {
        let (say, mut samples) = tokio::sync::mpsc::unbounded_channel();
        let line = Line::new(say);
        let data = line.clone();
        data.send(vec![1]);
        line.cut();
        data.send(vec![2]);
        assert_eq!(samples.recv().await, Some(vec![1]));
        assert_eq!(samples.recv().await, None);
    }
}
