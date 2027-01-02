use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    Audience, BrowserDone, BrowserSurface, Command, CommandEffect, CommandIo, Error, HostContext,
    Invocation, Picture, PictureHost, PictureToShow, PicturesForUser, RunBrowser, SessionOps,
    ShownPicture,
};
use tokio::io::AsyncWrite;

use super::*;
use crate::browser::BrowserCommand;

#[derive(Clone, Default)]
pub(crate) struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// An app that answers each line with the line.
struct App;

#[async_trait]
impl BrowserSurface for App {
    async fn run(&self, run: RunBrowser) -> Result<BrowserDone> {
        let said = format!("{} in {}\n", run.args.join("|"), run.cwd);
        let done = BrowserDone::new(2, said, "wrong\n");
        Ok(match run.args.first().map(String::as_str) {
            Some("picture") => done.with_picture("/9j/AAAA"),
            _ => done,
        })
    }

    fn cancel(&self, _: u64) {}
}

async fn ran(link: &BrowserLink, session: Option<Arc<dyn SessionOps>>) -> (i32, String, String) {
    let args = ["type", "e1", "two words"].map(str::to_owned).to_vec();
    let mut invocation = Invocation::new(args, PathBuf::from("/work"));
    invocation.session = session;
    let (out, err) = (Capture::default(), Capture::default());
    let io = CommandIo::new(out.clone(), err.clone());
    let code = BrowserCommand(link.clone()).invoke(invocation, io).await;
    (code.expect("it answers"), out.text(), err.text())
}

fn session() -> Option<Arc<dyn SessionOps>> {
    Some(Arc::new(FakeSession::new(|_| {
        unreachable!("nothing asks for a snapshot")
    })))
}

async fn commands(host: HostContext) -> Vec<(String, bool)> {
    let mut registry = Registry::new(ID);
    let config = PluginConfig::default().with_host(host);
    let plugin = plugin();
    plugin
        .register(&mut registry, &config)
        .await
        .expect("it registers");
    let there = registry.into_contributions();
    there
        .commands()
        .iter()
        .map(|it| (it.spec().name.clone(), it.available()))
        .collect()
}

#[tokio::test]
async fn the_command_is_there_only_when_an_app_offers_a_browser() {
    assert!(commands(HostContext::new()).await.is_empty());
    let none = HostContext::new().with_extension(BrowserLink::default());
    assert_eq!(commands(none).await, [("browser".to_owned(), false)]);
    let offered = HostContext::new().with_extension(BrowserLink::offered());
    assert_eq!(commands(offered).await, [("browser".to_owned(), true)]);
}

#[tokio::test]
async fn a_line_goes_to_the_app_as_it_is_and_so_does_what_it_says() {
    let link = BrowserLink::offered();
    let _app = link.attach(Arc::new(App));
    let (code, out, err) = ran(&link, session()).await;
    assert_eq!((code, err.as_str()), (2, "wrong\n"));
    assert_eq!(out, "type|e1|two words in /work\n");
}

/// A model that sees, or one that does not.
struct Eyes(bool, Mutex<Vec<Picture>>, Mutex<Vec<PictureToShow>>);

#[async_trait::async_trait]
impl PictureHost for Eyes {
    fn refusal(&self) -> Option<String> {
        (!self.0).then(|| "model m takes no image input".to_owned())
    }

    async fn show(&self, pictures: Vec<PictureToShow>, _: bool) -> PicturesForUser {
        let told = pictures.iter().map(|_| Ok((800, 600))).collect();
        self.2.lock().unwrap().extend(pictures);
        PicturesForUser::new(told, false)
    }

    async fn pictures(&self, pictures: Vec<Picture>) -> Vec<Result<ShownPicture>> {
        let take = |picture: Picture| {
            if !self.0 {
                return Err(Error::Invalid("model m takes no image input".to_owned()));
            }
            self.1.lock().unwrap().push(picture);
            Ok(ShownPicture::new(1, (1, 1), (1, 1)))
        };
        pictures.into_iter().map(take).collect()
    }
}

#[tokio::test]
async fn a_picture_goes_to_the_model_or_the_model_reads_why_not() {
    let link = BrowserLink::default();
    let _attached = link.attach(Arc::new(App));
    for sees in [true, false] {
        let eyes = Arc::new(Eyes(sees, Mutex::default(), Mutex::default()));
        let mut invocation = Invocation::new(vec!["picture".to_owned()], PathBuf::from("/work"));
        invocation.session = session();
        let (out, err) = (Capture::default(), Capture::default());
        let io = CommandIo::new(out.clone(), err.clone()).with_picture_host(eyes.clone());
        let exit = BrowserCommand(link.clone()).invoke(invocation, io).await;
        let taken = eyes.1.lock().unwrap();
        if sees {
            assert_eq!(exit.unwrap(), 2);
            assert_eq!(taken[0].bytes, b"\xff\xd8\xff\x00\x00\x00");
        } else {
            assert_eq!(exit.unwrap(), 1);
            assert!(taken.is_empty());
            assert_eq!(out.text(), "");
            assert!(
                err.text().contains("takes no image input"),
                "{}",
                err.text()
            );
            assert!(err.text().contains("`browser read`"), "{}", err.text());
        }
    }
}

#[tokio::test]
async fn a_picture_can_be_for_the_user_too() {
    let link = BrowserLink::default();
    let _attached = link.attach(Arc::new(App));
    for sees in [true, false] {
        let eyes = Arc::new(Eyes(sees, Mutex::default(), Mutex::default()));
        let words = ["picture", "--show", "-c", "The new\n page"];
        let words = words.map(str::to_owned).to_vec();
        let mut invocation = Invocation::new(words, PathBuf::from("/work"));
        invocation.session = session();
        let (out, err) = (Capture::default(), Capture::default());
        let io = CommandIo::new(out.clone(), err.clone()).with_picture_host(eyes.clone());
        let exit = BrowserCommand(link.clone()).invoke(invocation, io).await;
        assert_eq!(exit.unwrap(), 2, "what the app says: {}", err.text());
        assert!(
            out.text()
                .ends_with("page.jpg: shown to the user, 800 x 600\n"),
            "{}",
            out.text()
        );
        assert!(out.text().starts_with("picture in "), "{}", out.text());
        let shown = eyes.2.lock().unwrap();
        assert_eq!(shown[0].bytes, b"\xff\xd8\xff\x00\x00\x00");
        assert_eq!(shown[0].caption.as_deref(), Some("The new page"));
        assert_eq!(eyes.1.lock().unwrap().len(), usize::from(sees));
    }
}

#[tokio::test]
async fn a_caption_is_only_for_a_picture_that_the_user_sees() {
    let link = BrowserLink::default();
    let _attached = link.attach(Arc::new(App));
    for (words, problem) in [
        (&["picture", "-c", "x"][..], "-c goes with --show"),
        (&["picture", "--show", "-c"], "-c needs a text"),
    ] {
        let words = words.iter().map(|word| (*word).to_owned()).collect();
        let mut invocation = Invocation::new(words, PathBuf::from("/work"));
        invocation.session = session();
        let (out, err) = (Capture::default(), Capture::default());
        let io = CommandIo::new(out, err.clone());
        let exit = BrowserCommand(link.clone()).invoke(invocation, io).await;
        assert_eq!(exit.unwrap(), 2);
        assert!(err.text().contains(problem), "{}", err.text());
    }
}

#[tokio::test]
async fn it_says_when_there_is_nothing_to_use() {
    let link = BrowserLink::offered();
    let (code, _, err) = ran(&link, session()).await;
    assert_eq!(code, 1);
    assert_eq!(
        err,
        "error: the browser is in the Servo app for Mac, which is not running\n\
         hint: ask the user to open it\n"
    );
    let (code, _, err) = ran(&link, None).await;
    assert_eq!(
        (code, err.as_str()),
        (1, "error: browser works only in a session\n")
    );
}

#[tokio::test]
async fn only_the_model_s_own_line_can_use_it() {
    let command = BrowserCommand(BrowserLink::offered());
    let line =
        |words: &[&str]| -> Vec<_> { words.iter().map(|it| Some((*it).to_owned())).collect() };
    assert!(command.has_model_only() && command.honors_read_only());
    assert!(command.model_only(&line(&["open", "a.example"])));
    assert!(command.model_only(&[None]));
    assert!(!command.model_only(&line(&["--help"])));
    assert!(!command.model_only(&line(&["open", "--help"])));
    assert_eq!(command.audience(), Audience::Coordinator);
    assert_eq!(command.effect(&[]).await, CommandEffect::Session);
}

#[test]
fn every_subcommand_has_a_page_that_starts_with_how_it_is_used() {
    for (name, help) in pages::PAGES {
        assert!(
            help.starts_with(&format!("usage: browser {name}")),
            "{name}"
        );
        let listed = pages::HELP.split(['|', ' ', '\n']).any(|word| word == name);
        assert!(listed, "{name} is not in the help of the command");
    }
}
