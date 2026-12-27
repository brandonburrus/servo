//! Listening to the machine's microphone.

use tokio::sync::mpsc::UnboundedReceiver;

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
