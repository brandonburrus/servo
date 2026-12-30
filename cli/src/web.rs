//! `servo web`: the Mac app's page in a browser, each one an app of `servo rpc` in this process.

use servo_agent_core::ConfigOverride;

use crate::args::Fail;

/// Where it listens unless told otherwise.
#[cfg(feature = "web")]
const PORT: u16 = 5470;

#[cfg(not(feature = "web"))]
pub(crate) fn run(_: Option<u16>, _: &[ConfigOverride]) -> Result<u8, Fail> {
    Err(Fail::new(
        "the web interface is not in this build",
        "install servo from a release",
    ))
}

#[cfg(feature = "web")]
pub(crate) use serving::run;

#[cfg(feature = "web")]
mod serving {
    use std::io;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use servo_agent_plugin_web::{Control, Link, Listeners, PAGE, Web, ask, listen};
    use servo_agent_sdk::WEB_DIR;
    use servo_agent_sdk::signals::SignalWatcher;
    use tokio_util::task::TaskTracker;

    use super::{ConfigOverride, Fail, PORT};
    use crate::out::Out;
    use crate::{driving_runtime, rpc, sessions, style};

    /// How long the pages that are open have to leave their sessions, at the end.
    const LETS_GO: Duration = Duration::from_secs(6);

    pub(crate) fn run(port: Option<u16>, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
        if PAGE.is_empty() {
            return Err(Fail::new(
                "this build of servo has no page in it",
                "in the repository, run task mac:page and then build servo again",
            ));
        }
        let folder = sessions::home()?.join(WEB_DIR);
        let runtime = driving_runtime()?;
        let served = runtime.block_on(serve(&folder, port, overrides));
        // A page can have left something behind that never ends.
        runtime.abandon();
        served.map(|()| 0)
    }

    async fn serve(
        folder: &Path,
        port: Option<u16>,
        overrides: &[ConfigOverride],
    ) -> Result<(), Fail> {
        let apps = TaskTracker::new();
        let pipe = {
            let (apps, overrides) = (apps.clone(), overrides.to_vec());
            Box::new(move || rpc::piped(overrides.clone(), &apps))
        };
        let web = match Web::new(folder, PAGE, pipe, |browser| {
            style::say(format_args!("✓ {} signed in.", browser.name));
        }) {
            Ok(web) => Arc::new(web),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return again(folder, port).await;
            }
            Err(error) => {
                return Err(Fail::new(
                    format!("{} could not be read: {error}", folder.display()),
                    "it holds the browsers that are signed in; remove it to sign all of them out",
                ));
            }
        };
        if port.is_none() && std::env::var_os("SSH_CONNECTION").is_some() {
            return Err(over_ssh().await);
        }
        let on = listen(port.unwrap_or(PORT))
            .await
            .map_err(|error| taken(port.unwrap_or(PORT), &error))?;
        let control = Control::listen(folder).map_err(|error| {
            Fail::new(
                format!("another servo web could not reach this one: {error}"),
                format!("look at {}", folder.display()),
            )
            .exiting(1)
        })?;
        let mut signals = SignalWatcher::install().ok_or_else(|| {
            Fail::new("Ctrl+C could not be watched", "this is a bug in servo").exiting(1)
        })?;
        let link = Link {
            address: format!("http://localhost:{}", on.port()),
            code: web.code().map_err(|error| no_code(&error))?,
        };
        let mut out = Out::stdout();
        out.text(shown(&link))?;
        out.line("Ctrl+C ends it. Your sessions go on.")?;
        let served = served(&web, on, &control, &link.address, async {
            signals.recv().await;
        })
        .await;
        apps.close();
        let _ = tokio::time::timeout(LETS_GO, apps.wait()).await;
        served.map_err(|error| {
            Fail::new(
                format!("the web interface stopped: {error}"),
                "run servo web again",
            )
            .exiting(1)
        })
    }

    async fn served(
        web: &Arc<Web>,
        on: Listeners,
        control: &Control,
        address: &str,
        stopped: impl Future<Output = ()>,
    ) -> io::Result<()> {
        tokio::select! {
            served = Arc::clone(web).serve(on, stopped) => served,
            () = control.serve(Arc::clone(web), address) => Ok(()),
        }
    }

    /// One runs already, so a new link to that is what is wanted.
    async fn again(folder: &Path, port: Option<u16>) -> Result<(), Fail> {
        let link = ask(folder).await.map_err(|error| {
            Fail::new(
                format!("another servo web runs and does not answer: {error}"),
                "end it with Ctrl+C in its terminal, then run servo web again",
            )
            .exiting(1)
        })?;
        if port.is_some_and(|port| port != 0 && !link.address.ends_with(&format!(":{port}"))) {
            return Err(Fail::new(
                format!("servo web runs already, at {}", link.address),
                "leave out --port for a link to it, or end it first",
            ));
        }
        Out::stdout().text(shown(&link))
    }

    pub(super) fn shown(link: &Link) -> String {
        let Link { address, code } = link;
        format!(
            "Servo is at {address}\n\
             Sign in:    {address}/#{code}\n            \
             Works once, for 5 minutes. Run servo web again for another.\n"
        )
    }

    fn no_code(error: &io::Error) -> Fail {
        Fail::new(
            format!("the system gives no random numbers: {error}"),
            "run servo web again",
        )
        .exiting(1)
    }

    fn taken(port: u16, error: &io::Error) -> Fail {
        let why = match error.kind() {
            io::ErrorKind::AddrInUse => "another program has it".to_owned(),
            _ => error.to_string(),
        };
        Fail::new(
            format!("port {port} can't be listened on: {why}"),
            "end that program, or name another port with servo web --port <N>",
        )
        .exiting(1)
    }

    /// Through a tunnel the page of this machine has the address `localhost` of the one that
    /// the owner sits at, so each machine needs a port of its own.
    async fn over_ssh() -> Fail {
        // One that is free here is as good a guess as any for one that is free there.
        let port = match listen(0).await {
            Ok(on) => on.port(),
            Err(_) => 7612,
        };
        Fail::new(
            "over SSH, Servo needs a port that no other machine of yours uses",
            format!(
                "servo web --port {port}, and on the computer in front of you:\n  \
                 ssh -o ExitOnForwardFailure=yes -L 127.0.0.1:{port}:localhost:{port} \
                 -L '[::1]:{port}:localhost:{port}' <host>"
            ),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_link_has_the_code_where_no_server_sees_it() {
            let link = Link {
                address: "http://localhost:5470".into(),
                code: "7K3M-Q9TX-4HBC".into(),
            };
            assert_eq!(
                shown(&link),
                "Servo is at http://localhost:5470\n\
                 Sign in:    http://localhost:5470/#7K3M-Q9TX-4HBC\n            \
                 Works once, for 5 minutes. Run servo web again for another.\n"
            );
        }

        #[tokio::test]
        async fn a_second_one_prints_a_link_and_starts_no_server() {
            let home = tempfile::tempdir().expect("a folder");
            let pipe = Box::new(|| tokio::io::duplex(1).0);
            let web = Arc::new(Web::new(home.path(), &[], pipe, |_| {}).expect("a server"));
            let control = Control::listen(home.path()).expect("a socket");
            let answering = control.serve(web, "http://localhost:5470");
            tokio::pin!(answering);
            for (port, is_fine) in [
                (None, true),
                (Some(5470), true),
                (Some(0), true),
                (Some(5471), false),
            ] {
                let second = serve(home.path(), port, &[]);
                let done = tokio::select! {
                    done = second => done,
                    () = &mut answering => unreachable!(),
                };
                assert_eq!(done.is_ok(), is_fine, "{port:?}");
            }
        }

        #[tokio::test]
        async fn a_port_that_is_taken_is_named() {
            let on = listen(0).await.expect("a port");
            let error = listen(on.port()).await.expect_err("it is taken");
            let fail = taken(on.port(), &error);
            assert_eq!(fail.code(), 1);
            assert!(fail.to_string().contains("another program has it"));
        }
    }
}
