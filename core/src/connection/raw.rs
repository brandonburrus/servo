//! A connection to a host for whoever passes its messages on, and reads few of them.
//!
//! [`Client`](super::Client) is for a surface: it reads every message, and drops pieces of a
//! reply for one that is slow. Here each message comes as it was written.

use servo_agent_plugin_sdk::protocol::connection::{Hello, Leave, PROTOCOL, Welcome};
use servo_agent_plugin_sdk::{Error, Result};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, ReadHalf};

use super::client::{MESSAGE_MOST, PATIENCE, lost};
use super::wire::{Incoming, Lane, Outbound, Reader, encode_call};

/// The number of the greeting. Whoever has the connection counts on from here.
pub const GREETING: u64 = 1;

/// A host that was greeted.
pub struct RawHost<S> {
    pub welcome: Welcome,
    /// What the host says, from the answer to the greeting on. It ends with the connection.
    pub from_host: Reader<ReadHalf<S>>,
    /// What is on its way to the host. Closing it ends the connection.
    pub to_host: Outbound,
}

impl<S> std::fmt::Debug for RawHost<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawHost")
            .field("welcome", &self.welcome)
            .finish_non_exhaustive()
    }
}

impl<S: AsyncRead + AsyncWrite + Send + 'static> RawHost<S> {
    /// Greet the host at the other end of `stream`. A task of its own on the current runtime
    /// writes to it.
    pub async fn greet(stream: S, hello: &Hello) -> Result<Self> {
        let (read, write) = tokio::io::split(stream);
        let to_host = Outbound::new();
        let writes = to_host.clone();
        tokio::spawn(async move {
            let mut write = Box::pin(write);
            // A host that takes nothing any more is gone, which its end of the stream says.
            let _ = writes.write_to(&mut write).await;
            // The other half is still read, so the host would not hear of the end by itself.
            let _ = write.shutdown().await;
        });
        let mut from_host = Reader::new(read, MESSAGE_MOST);
        let greeting = encode_call(GREETING, hello)
            .map_err(|error| Error::Other(format!("the greeting could not be written: {error}")))?;
        to_host.push(Lane::Ordered, greeting);
        let welcome = tokio::time::timeout(PATIENCE, answer(&mut from_host)).await;
        let welcome = welcome.unwrap_or_else(|_| {
            let silent = "the session's host does not answer";
            Err(Error::Timeout(silent.to_owned()))
        });
        match welcome {
            Ok(welcome) => Ok(Self {
                welcome,
                from_host,
                to_host,
            }),
            Err(error) => {
                to_host.close();
                Err(error)
            }
        }
    }

    /// Whether the host speaks this build's protocol. All that can be done with one that does
    /// not is to leave it or to end it.
    #[must_use]
    pub fn is_compatible(&self) -> bool {
        self.welcome.protocol == PROTOCOL
    }

    /// Say goodbye, and let go of the connection once that is on its way.
    pub fn leave(self) {
        if let Ok(leave) = encode_call(GREETING + 1, &Leave::default()) {
            self.to_host.push(Lane::Ordered, leave);
        }
        self.to_host.close();
    }
}

/// What the host answers the greeting with. It says nothing before that.
async fn answer<R: AsyncRead + Unpin>(from_host: &mut Reader<R>) -> Result<Welcome> {
    loop {
        match from_host.next().await {
            Ok(Some(Incoming::Reply {
                id: GREETING,
                result,
            })) => {
                return serde_json::from_str(result?.get()).map_err(|error| {
                    Error::Decode(format!("the greeting's answer could not be read: {error}"))
                });
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return Err(lost()),
        }
    }
}
