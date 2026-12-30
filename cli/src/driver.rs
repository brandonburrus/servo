//! The runtime that sessions are driven on, and how it ends.

use std::ops::Deref;
use std::time::Duration;

use tokio::runtime::Runtime;

/// How long the end waits for a sign-in to GitHub that is just being renewed.
const RENEWS: Duration = Duration::from_secs(5);

/// A runtime whose end waits for what is being written, and for nobody's keychain prompt.
///
/// Dropping one waits for its blocking pool, because a config write still under way must
/// not be cut off. A read of the keychain is there too, and it can wait for a person or
/// for another servo, though whoever wanted the secret has left.
#[derive(Debug)]
pub(crate) struct Driver(Option<Runtime>);

impl Driver {
    pub(crate) fn over(runtime: Runtime) -> Self {
        Self(Some(runtime))
    }

    /// End it without waiting for anything but a sign-in that would be lost.
    pub(crate) fn abandon(mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
            servo_agent_plugin_github::settle(RENEWS);
        }
    }
}

impl Deref for Driver {
    type Target = Runtime;

    fn deref(&self) -> &Runtime {
        self.0.as_ref().expect("it is there until it ends")
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let Some(runtime) = self.0.take() else {
            return;
        };
        servo_agent_plugin_secrets::give_up_reads_during(|| drop(runtime));
        servo_agent_plugin_github::settle(RENEWS);
    }
}
