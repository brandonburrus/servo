//! Voice input outside a session: the process that listens for a terminal, and
//! `servo voice rm`.

//!
//! A build without the `voice` feature starts no such process, and says so to
//! `servo voice rm`.

#[cfg(feature = "voice")]
pub(crate) use linked::{is_helper, listen, remove, rm};
#[cfg(not(feature = "voice"))]
pub(crate) use unlinked::{is_helper, listen, rm};

#[cfg(feature = "voice")]
mod linked {
    use std::ffi::OsStr;
    use std::process::ExitCode;

    use servo_agent_core::Sources;

    use crate::args::{Access, Fail};
    use crate::verbs::Denial;
    use crate::{app, sessions, usage};

    fn servo_home() -> Result<std::path::PathBuf, Fail> {
        let home = Sources::from_process()
            .map_err(app::fail_from)?
            .servo_home()
            .ok_or_else(|| {
                Fail::new(
                    "there is no home directory that holds the voice model",
                    "set SERVO_HOME, or HOME, and try again",
                )
            })?;
        Ok(sessions::absolute_home(&home).unwrap_or(home))
    }

    /// Whether this process was started to listen for a terminal. It is no command: nobody
    /// types it, so no help names it.
    pub(crate) fn is_helper(argv0: &OsStr) -> bool {
        argv0 == servo_agent_plugin_voice::HELPER_NAME
    }

    /// Listen and recognize for the terminal that started this process.
    pub(crate) fn listen(access: Access) -> ExitCode {
        if access == Access::AgentBash {
            return usage(Denial::Voice.fail());
        }
        let home = match servo_home() {
            Ok(home) => home,
            Err(fail) => return usage(fail),
        };
        let listened = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .and_then(|runtime| {
                let listened = runtime.block_on(servo_agent_plugin_voice::listen(&home));
                // A read of standard input that never ends must not hold the process.
                runtime.shutdown_background();
                listened
            });
        match listened {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }
    }

    /// Delete what was downloaded to `home`, and say how many bytes that was.
    pub(crate) fn remove(home: &std::path::Path) -> Result<u64, Fail> {
        servo_agent_plugin_voice::remove(home).map_err(|error| match error.kind() {
            std::io::ErrorKind::WouldBlock => Fail::new(
                "the voice model is being downloaded",
                "wait for the download to end, or close the terminal that runs it",
            ),
            std::io::ErrorKind::ResourceBusy => Fail::new(
                "the voice model is in use",
                "close the terminal that records with it, or wait 5 minutes after its last \
                 recording, then try again",
            ),
            _ => Fail::new(
                format!("the voice model could not be removed: {error}"),
                "check the permissions of the models folder in Servo's home",
            ),
        })
    }

    /// `servo voice rm`: delete the downloaded model and the program that runs it.
    pub(crate) fn rm() -> Result<String, Fail> {
        Ok(match remove(&servo_home()?)? {
            0 => "No voice model is downloaded.".to_owned(),
            bytes => format!(
                "Removed the voice model, {} MB. /voice downloads it again.",
                bytes.div_ceil(1_000_000)
            ),
        })
    }
}

#[cfg(not(feature = "voice"))]
mod unlinked {
    use std::ffi::OsStr;
    use std::process::ExitCode;

    use crate::args::{Access, Fail};

    pub(crate) fn is_helper(_argv0: &OsStr) -> bool {
        false
    }

    pub(crate) fn listen(_access: Access) -> ExitCode {
        ExitCode::FAILURE
    }

    pub(crate) fn rm() -> Result<String, Fail> {
        Err(Fail::new(
            "this build has no voice input",
            "install a build that has it; the default build does",
        ))
    }
}
