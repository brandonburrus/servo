//! `servo web`: the Mac app's page in a browser, each one an app of `servo rpc` in this process.

use servo_agent_core::ConfigOverride;

use crate::args::{Fail, WebArgs};

/// Where it listens unless told otherwise.
#[cfg(feature = "web")]
const PORT: u16 = servo_agent_plugin_sdk::DEFAULT_WEB_PORT;

#[cfg(not(feature = "web"))]
pub(crate) fn run(_: WebArgs, _: &[ConfigOverride]) -> Result<u8, Fail> {
    Err(Fail::new(
        "the web interface is not in this build",
        "install servo from a release",
    ))
}

#[cfg(feature = "web")]
pub(crate) use serving::run;

#[cfg(feature = "web")]
mod serving {
    use std::io::{self, IsTerminal};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde_json::json;
    use servo_agent_plugin_sdk::signals::SignalWatcher;
    use servo_agent_plugin_sdk::{Role, WEB_DIR};
    use servo_agent_plugin_web::{
        Control, Link, Listeners, PAGE, Password, Reply, Request, Seen, Web, listen, tell,
    };
    use tokio_util::task::TaskTracker;

    use super::{ConfigOverride, Fail, PORT, WebArgs};
    use crate::out::Out;
    use crate::style::{self, Ink};
    use crate::table::{self, Gives, column, printable_json};
    use crate::{driving_runtime, rpc, secrets, sessions};

    /// How long the pages that are open have to leave their sessions, at the end.
    const LETS_GO: Duration = Duration::from_secs(6);

    pub(crate) fn run(args: WebArgs, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
        match args {
            WebArgs::Serve { port, plugins } => run_server(port, plugins, overrides),
            other => {
                let folder = sessions::home()?.join(WEB_DIR);
                driving_runtime()?.block_on(manage(&folder, other))
            }
        }
    }

    /// Everything but serving, whether a server runs or not.
    async fn manage(folder: &Path, args: WebArgs) -> Result<u8, Fail> {
        match args {
            WebArgs::Password { remove: true } => password(folder, None).await,
            WebArgs::Password { remove: false } => password(folder, Some(typed()?)).await,
            WebArgs::Status { json } => status(folder, json).await,
            WebArgs::Forget { browser } => forget(folder, browser.as_deref()).await,
            WebArgs::Serve { .. } => Ok(0),
        }
    }

    fn run_server(
        port: Option<u16>,
        plugins: Vec<PathBuf>,
        overrides: &[ConfigOverride],
    ) -> Result<u8, Fail> {
        if PAGE.is_empty() {
            return Err(Fail::new(
                "this build of servo has no page in it",
                "in the repository, run task mac:page and then build servo again",
            ));
        }
        let folder = sessions::home()?.join(WEB_DIR);
        let runtime = driving_runtime()?;
        let is_over_ssh = std::env::var_os("SSH_CONNECTION").is_some();
        let served = runtime.block_on(async {
            let mut signals = SignalWatcher::install().ok_or_else(|| {
                Fail::new("Ctrl+C could not be watched", "this is a bug in servo").exiting(1)
            })?;
            let stopped = async move {
                signals.recv().await;
            };
            serve(&folder, port, is_over_ssh, plugins, overrides, stopped).await
        });
        // A page can have left something behind that never ends.
        runtime.abandon();
        served.map(|()| 0)
    }

    async fn serve(
        folder: &Path,
        port: Option<u16>,
        is_over_ssh: bool,
        plugins: Vec<PathBuf>,
        overrides: &[ConfigOverride],
        stopped: impl Future<Output = ()>,
    ) -> Result<(), Fail> {
        let apps = TaskTracker::new();
        let pipe = {
            let (apps, overrides) = (apps.clone(), overrides.to_vec());
            let plugins = plugins.clone();
            Box::new(move || rpc::piped(overrides.clone(), plugins.clone(), &apps))
        };
        let web = match Web::new(folder, PAGE, pipe, |browser| {
            style::say(format_args!("✓ {} signed in.", browser.name));
        }) {
            Ok(web) => Arc::new(web),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                if !plugins.is_empty() {
                    return Err(Fail::new(
                        "servo web runs already, and its sessions do not have this plugin",
                        "end that one, and then start it with --plugin",
                    ));
                }
                return again(folder, port).await;
            }
            Err(error) => {
                return Err(Fail::new(
                    format!("{} could not be read: {error}", folder.display()),
                    "it holds the browsers that are signed in; remove it to sign all of them out",
                ));
            }
        };
        if port.is_none() && is_over_ssh {
            return Err(over_ssh().await);
        }
        let port = port.unwrap_or(PORT);
        let on = listen(port).await.map_err(|error| taken(port, &error))?;
        // A free one is used once, and with it the sign-ins there. One that was taken is left to
        // whoever has it.
        if port != 0 {
            web.keep_port(port).map_err(|error| {
                Fail::new(
                    format!("port {port} could not be kept from commands: {error}"),
                    format!("look at {}", folder.display()),
                )
                .exiting(1)
            })?;
        }
        let control = Control::listen(folder).map_err(|error| {
            Fail::new(
                format!("another servo web could not reach this one: {error}"),
                format!("look at {}", folder.display()),
            )
            .exiting(1)
        })?;
        let link = Link {
            address: format!("http://localhost:{}", on.port()),
            code: web.code().map_err(|error| no_code(&error))?,
        };
        let mut out = Out::stdout();
        out.text(shown(&link, &style::stdout_ink()))?;
        out.line("Ctrl+C ends it. Your sessions go on.")?;
        let served = served(&web, on, &control, &link.address, stopped).await;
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
        let link = match tell(folder, Request::Link).await {
            Ok(Reply::Link(link)) => link,
            Ok(other) => return Err(unanswered(&failure(other))),
            Err(error) => return Err(unanswered(&error)),
        };
        if port.is_some_and(|port| port != 0 && !link.address.ends_with(&format!(":{port}"))) {
            return Err(Fail::new(
                format!("servo web runs already, at {}", link.address),
                "leave out --port for a link to it, or end it first",
            ));
        }
        Out::stdout().text(shown(&link, &style::stdout_ink()))
    }

    /// Have the web interface do what `request` says, whether one runs or not.
    async fn told(folder: &Path, request: Request) -> Result<Reply, Fail> {
        match tell(folder, request).await {
            Ok(Reply::Failed(why)) => Err(unanswered(&why)),
            Ok(reply) => Ok(reply),
            Err(error) => Err(unanswered(&error)),
        }
    }

    fn failure(reply: Reply) -> String {
        match reply {
            Reply::Failed(why) => why,
            _ => "it is of another version".to_owned(),
        }
    }

    fn unanswered(why: &dyn std::fmt::Display) -> Fail {
        Fail::new(
            format!("the web interface could not do that: {why}"),
            "if one runs, end it with Ctrl+C in its terminal, then run this again",
        )
        .exiting(1)
    }

    async fn password(folder: &Path, password: Option<Password>) -> Result<u8, Fail> {
        let is_gone = password.is_none();
        let Reply::Done(count) = told(folder, Request::Password(password)).await? else {
            return Err(unanswered(&"it is of another version"));
        };
        let mut out = Out::stdout();
        out.line(if is_gone {
            "✓ The access password is gone. A new browser still needs a link.".to_owned()
        } else {
            let asked = match count {
                0 => String::new(),
                1 => " The signed-in browser is asked for it now.".to_owned(),
                count => format!(" {count} signed-in browsers are asked for it now."),
            };
            format!("✓ The access password is set.{asked}")
        })?;
        Ok(0)
    }

    /// The password that the owner types twice, or that stdin has.
    fn typed() -> Result<Password, Fail> {
        let first = secrets::read_unseen("New password: ")?;
        let password = password_of(first.expose_secret())?;
        if io::stdin().is_terminal()
            && secrets::read_unseen("Once more: ")?.expose_secret() != first.expose_secret()
        {
            return Err(Fail::new(
                "the two are not the same, so nothing was changed",
                "run servo web password again",
            ));
        }
        Ok(password)
    }

    fn password_of(text: &str) -> Result<Password, Fail> {
        Password::new(text).map_err(|error| {
            Fail::new(
                format!("this can't be the password: {error}"),
                "a few words in a row are easy to remember and hard to guess",
            )
        })
    }

    async fn status(folder: &Path, as_json: bool) -> Result<u8, Fail> {
        let Reply::Status {
            address,
            has_password,
            browsers,
        } = told(folder, Request::Status).await?
        else {
            return Err(unanswered(&"it is of another version"));
        };
        let mut out = Out::stdout();
        if as_json {
            let all: Vec<_> = browsers
                .iter()
                .map(|it| {
                    json!({
                        "id": it.id, "name": it.name, "address": it.address, "let_in_by": it.by,
                        "since": it.since, "seen": it.seen, "open": it.is_here, "passkey": it.has_passkey,
                    })
                })
                .collect();
            let status = json!({ "address": address, "password": has_password, "browsers": all });
            out.line(printable_json(status.to_string()))?;
        } else {
            out.text(described(
                address.as_deref(),
                has_password,
                &browsers,
                &style::stdout_ink(),
            ))?;
        }
        Ok(u8::from(address.is_none()))
    }

    fn described(
        address: Option<&str>,
        has_password: bool,
        browsers: &[Seen],
        ink: &Ink,
    ) -> String {
        let runs = match address {
            Some(address) => format!("Servo is at {}", ink.paint(Role::Accent, address)),
            None => "The web interface is not running. servo web starts it.".to_owned(),
        };
        let password = match has_password {
            true => "An access password is set.",
            false => "No access password is set.",
        };
        if browsers.is_empty() {
            return format!("{runs}\n{password}\nNo browser is signed in.\n");
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |it| it.as_secs());
        let headers = vec![
            column("BROWSER", Gives::Title),
            column("AT", Gives::Start),
            column("LET IN BY", Gives::End),
            column("LAST THERE", Gives::Nothing),
            column("ID", Gives::Nothing),
        ];
        let rows = browsers.iter().map(|it| {
            vec![
                it.name.clone(),
                it.address.clone(),
                it.by.clone().unwrap_or_else(|| "a terminal".into()),
                match it.is_here {
                    true => "open now".to_owned(),
                    false => ago(now.saturating_sub(it.seen)),
                },
                it.id.clone(),
            ]
        });
        let table = table::render(headers, rows.collect());
        format!("{runs}\n{password}\n\n{table}")
    }

    fn ago(seconds: u64) -> String {
        match seconds {
            0..60 => "just now".to_owned(),
            60..3600 => format!("{}m ago", seconds / 60),
            3600..86_400 => format!("{}h ago", seconds / 3600),
            _ => format!("{}d ago", seconds / 86_400),
        }
    }

    async fn forget(folder: &Path, named: Option<&str>) -> Result<u8, Fail> {
        let Reply::Status { browsers, .. } = told(folder, Request::Status).await? else {
            return Err(unanswered(&"it is of another version"));
        };
        let ids = match named {
            Some(named) => vec![one_of(&browsers, named)?],
            None => browsers.iter().map(|it| it.id.clone()).collect(),
        };
        let Reply::Done(count) = told(folder, Request::Forget(ids)).await? else {
            return Err(unanswered(&"it is of another version"));
        };
        Out::stdout().line(match count {
            0 => "No browser was signed in.".to_owned(),
            1 => "✓ Signed out 1 browser.".to_owned(),
            count => format!("✓ Signed out {count} browsers."),
        })?;
        Ok(0)
    }

    /// The ID of the one browser that `named` is the name or the ID of.
    fn one_of(browsers: &[Seen], named: &str) -> Result<String, Fail> {
        if let Some(it) = browsers.iter().find(|it| it.id == named) {
            return Ok(it.id.clone());
        }
        let mut all = browsers
            .iter()
            .filter(|it| it.name.eq_ignore_ascii_case(named));
        match (all.next(), all.next()) {
            (Some(it), None) => Ok(it.id.clone()),
            (Some(_), Some(_)) => Err(Fail::new(
                format!("several browsers are named {named}"),
                "name it by its ID, which servo web status shows",
            )),
            (None, _) => Err(Fail::new(
                format!("no browser named {named} is signed in"),
                "servo web status lists them",
            )),
        }
    }

    pub(super) fn shown(link: &Link, ink: &Ink) -> String {
        let Link { address, code } = link;
        let sign_in = ink.paint(Role::Accent, &format!("{address}/#{code}"));
        let address = ink.paint(Role::Accent, address);
        format!(
            "Servo is at {address}\n\
             Sign in:    {sign_in}\n            \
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
        use servo_agent_plugin_sdk::palette::{Palette, Theme};

        use super::*;

        #[test]
        fn the_link_has_the_code_where_no_server_sees_it() {
            let link = Link {
                address: "http://localhost:5470".into(),
                code: "7K3M-Q9TX-4HBC".into(),
            };
            assert_eq!(
                shown(&link, &Ink::plain_text()),
                "Servo is at http://localhost:5470\n\
                 Sign in:    http://localhost:5470/#7K3M-Q9TX-4HBC\n            \
                 Works once, for 5 minutes. Run servo web again for another.\n"
            );
        }

        #[test]
        fn links_have_servos_accent() {
            let ink = Ink::of(Palette::new(Theme::dark(), false, false));
            let cyan = |text: &str| ink.paint(Role::Accent, text);
            let link = Link {
                address: "http://localhost:5470".into(),
                code: "7K3M-Q9TX-4HBC".into(),
            };
            let said = shown(&link, &ink);
            assert!(said.contains(&cyan("http://localhost:5470/#7K3M-Q9TX-4HBC")));
            assert!(said.contains(&cyan("http://localhost:5470")));
            assert_ne!(cyan("a"), "a");
            let status = described(Some("http://localhost:5470"), false, &[], &ink);
            assert!(status.contains(&cyan("http://localhost:5470")));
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
                let second = serve(
                    home.path(),
                    port,
                    true,
                    Vec::new(),
                    &[],
                    std::future::pending(),
                );
                let done = tokio::select! {
                    done = second => done,
                    () = &mut answering => unreachable!(),
                };
                assert_eq!(done.is_ok(), is_fine, "{port:?}");
            }
        }

        fn browser(id: &str, name: &str) -> Seen {
            serde_json::from_value(json!({
                "id": id, "name": name, "address": "http://localhost:5470", "since": 0, "seen": 0,
                "is_here": id == "a", "is_own": false,
            }))
            .expect("a browser")
        }

        #[test]
        fn a_browser_is_named_by_its_name_or_its_id() {
            let all = ["Safari on Mac", "Chrome on Mac", "Chrome on Mac"];
            let ids = ["a", "b", "c"];
            let all: Vec<Seen> = ids
                .iter()
                .zip(all)
                .map(|(id, name)| browser(id, name))
                .collect();
            assert_eq!(one_of(&all, "safari on mac").expect("one"), "a");
            assert_eq!(one_of(&all, "c").expect("one"), "c");
            let several = one_of(&all, "Chrome on Mac").expect_err("two");
            assert!(several.to_string().contains("several"));
            one_of(&all, "Edge").expect_err("none");
        }

        #[test]
        fn the_status_says_who_is_there() {
            let none = described(None, false, &[], &Ink::plain_text());
            assert_eq!(
                none,
                "The web interface is not running. servo web starts it.\n\
                 No access password is set.\nNo browser is signed in.\n"
            );
            let one = described(
                Some("http://localhost:5470"),
                true,
                &[browser("a", "Safari")],
                &Ink::plain_text(),
            );
            assert!(
                one.starts_with("Servo is at http://localhost:5470\nAn access password is set.")
            );
            assert!(
                one.contains("Safari") && one.contains("open now") && one.contains("a terminal")
            );
            let times = [
                (5, "just now"),
                (120, "2m ago"),
                (7200, "2h ago"),
                (200_000, "2d ago"),
            ];
            for (seconds, said) in times {
                assert_eq!(ago(seconds), said);
            }
        }

        #[tokio::test]
        async fn it_serves_until_it_is_stopped_and_is_managed_from_elsewhere() {
            let home = tempfile::tempdir().expect("a folder");
            let folder = home.path();
            let over_ssh = serve(folder, None, true, Vec::new(), &[], std::future::pending()).await;
            let hint = over_ssh
                .expect_err("it needs a port of its own")
                .to_string();
            assert!(hint.contains("over SSH"), "{hint}");

            let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
            let serving = serve(folder, Some(0), true, Vec::new(), &[], async {
                let _ = stopped.await;
            });
            let managing = async {
                while !matches!(
                    tell(folder, Request::Status).await,
                    Ok(Reply::Status {
                        address: Some(_),
                        ..
                    })
                ) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let set = password_of("correct horse").expect("it is long enough");
                assert_eq!(password(folder, Some(set)).await.expect("it is told"), 0);
                assert_eq!(status(folder, true).await.expect("it is told"), 0);
                let none = manage(
                    folder,
                    WebArgs::Forget {
                        browser: Some("one".into()),
                    },
                )
                .await;
                none.expect_err("nobody has this name");
                assert_eq!(forget(folder, None).await.expect("it is told"), 0);
                stop.send(()).expect("it still serves");
            };
            let (served, ()) = tokio::join!(serving, managing);
            served.expect("it was stopped");
            // Without one that runs it works too, and the exit code says so.
            let status = WebArgs::Status { json: false };
            assert_eq!(manage(folder, status).await.expect("read"), 1);
            let gone = WebArgs::Password { remove: true };
            assert_eq!(manage(folder, gone).await.expect("written"), 0);
            password_of("short").expect_err("it is too short");
        }

        #[test]
        fn a_reply_that_is_no_link_is_explained() {
            assert_eq!(failure(Reply::Failed("no room".into())), "no room");
            assert!(failure(Reply::Done(0)).contains("version"));
            assert_eq!(unanswered(&"why").code(), 1);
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
