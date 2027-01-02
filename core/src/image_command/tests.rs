use std::path::Path;
use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::{Error, FileHost, PictureHost, PicturesForUser};

use super::*;

/// The files that can be read, and a model that sees them or does not.
#[derive(Default)]
struct Host {
    files: Vec<(&'static str, Vec<u8>)>,
    blind: bool,
    /// An agent, whom no user looks at.
    alone: bool,
    /// Two pictures that are compared have the same proportions.
    alike: bool,
    seen: Mutex<Vec<Picture>>,
    shown: Mutex<Vec<(Vec<PictureToShow>, bool)>>,
}

#[async_trait]
impl FileHost for Host {
    async fn read_file(&self, _cwd: &Path, path: &str, _most: usize) -> Result<Vec<u8>> {
        if path == "waits" {
            std::future::pending::<()>().await;
        }
        let file = self.files.iter().find(|(name, _)| *name == path);
        file.map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| Error::Process("it could not be read: no such file".to_owned()))
    }
}

#[async_trait]
impl PictureHost for Host {
    fn refusal(&self) -> Option<String> {
        self.blind
            .then(|| "model m takes no image input".to_owned())
    }

    async fn pictures(&self, pictures: Vec<Picture>) -> Vec<Result<ShownPicture>> {
        let mut seen = self.seen.lock().expect("not poisoned");
        let shown = pictures.iter().map(|picture| {
            Ok(ShownPicture::new(1, (2880, 1800), (1568, 980)).with_region(picture.region))
        });
        let shown = shown.collect();
        seen.extend(pictures);
        shown
    }

    fn show_refusal(&self) -> Option<String> {
        self.alone.then(|| "only the session".to_owned())
    }

    async fn show(&self, pictures: Vec<PictureToShow>, compare: bool) -> PicturesForUser {
        let size = |picture: &PictureToShow| match picture.name.as_str() {
            "broken.png" => Err(Error::Invalid("it is damaged".to_owned())),
            _ => Ok((2360, 1280)),
        };
        let told = pictures.iter().map(size).collect();
        self.shown
            .lock()
            .expect("not poisoned")
            .push((pictures, compare));
        PicturesForUser::new(told, compare && self.alike)
    }
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl tokio::io::AsyncWrite for Capture {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.0.lock().expect("not poisoned").extend(bytes);
        std::task::Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("not poisoned").clone()).expect("text")
    }
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

async fn ran(host: &Arc<Host>, words: &[&str]) -> (i32, String, String) {
    let (out, err) = (Capture::default(), Capture::default());
    let io = CommandIo::new(out.clone(), err.clone())
        .with_file_host(Arc::clone(host) as _)
        .with_picture_host(Arc::clone(host) as _);
    let invocation = Invocation::new(argv(words), "/work".into());
    let code = ImageCommand.invoke(invocation, io).await.expect("it ends");
    (code, out.text(), err.text())
}

async fn viewed(host: &Arc<Host>, words: &[&str]) -> (i32, String, String) {
    ran(host, &[&["view"], words].concat()).await
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

#[tokio::test]
async fn each_file_stands_for_itself() {
    let host = Arc::new(Host {
        files: vec![
            ("out/shot.png", PNG.to_vec()),
            ("a\nb\u{202e}.png", PNG.to_vec()),
            ("page", b"%PDF-1.7".to_vec()),
        ],
        ..Host::default()
    });
    let (code, out, err) =
        viewed(&host, &["out/shot.png", "none", "page", "a\nb\u{202e}.png"]).await;
    assert_eq!((code, err.as_str()), (1, ""));
    assert_eq!(
        out,
        "out/shot.png: 2880 x 1800, shown at 1568 x 980\n\
         none: not shown: it could not be read: no such file\n\
         page: not shown: it is a PDF, so convert it to a PNG first\n\
         a\\nb\\u{202e}.png: 2880 x 1800, shown at 1568 x 980\n"
    );
    let seen = host.seen.lock().expect("not poisoned");
    assert_eq!(seen[0].name, "shot.png");
    assert_eq!(seen.len(), 2);
}

#[tokio::test]
async fn a_region_goes_with_its_picture_and_is_said() {
    let host = Arc::new(Host {
        files: vec![("shot.png", PNG.to_vec())],
        ..Host::default()
    });
    for words in [
        &["--region", "10,20,300,200", "shot.png"][..],
        &["shot.png", "--region=10, 20, 300, 200"],
    ] {
        let (code, out, _) = viewed(&host, words).await;
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "shot.png: 2880 x 1800, region 10,20,300,200, shown at 1568 x 980\n"
        );
    }
    let seen = host.seen.lock().expect("not poisoned");
    assert_eq!(seen[0].region, Some(PictureRegion::new(10, 20, 300, 200)));
}

#[tokio::test]
async fn a_model_that_cannot_see_reads_why_and_no_file_is_opened() {
    let host = Arc::new(Host {
        blind: true,
        ..Host::default()
    });
    let (code, out, err) = viewed(&host, &["waits"]).await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(err, "image view: model m takes no image input\n");
}

#[tokio::test]
async fn it_stops_when_the_call_does() {
    for what in ["view", "show"] {
        let host = Arc::new(Host::default());
        let io = CommandIo::new(Capture::default(), Capture::default())
            .with_file_host(Arc::clone(&host) as _)
            .with_picture_host(host as _);
        let invocation = Invocation::new(argv(&[what, "waits"]), "/work".into());
        let cancel = invocation.cancel.clone();
        let (code, ()) = tokio::join!(ImageCommand.invoke(invocation, io), async {
            cancel.cancel()
        });
        assert_eq!(code.expect("it ends"), 1);
    }
}

fn host_with_pictures() -> Host {
    let named = |name| (name, PNG.to_vec());
    Host {
        files: vec![
            named("out/before.png"),
            named("after.png"),
            named("broken.png"),
        ],
        ..Host::default()
    }
}

#[tokio::test]
async fn the_user_is_shown_the_files_of_one_call_together() {
    let host = Arc::new(Host {
        blind: true,
        ..host_with_pictures()
    });
    let words = [
        "show",
        "out/before.png",
        "-c",
        " The old\n one ",
        "none",
        "broken.png",
        "after.png",
    ];
    let (code, out, err) = ran(&host, &words).await;
    assert_eq!((code, err.as_str()), (1, ""));
    assert_eq!(
        out,
        "out/before.png: shown to the user, 2360 x 1280\n\
         none: not shown: it could not be read: no such file\n\
         broken.png: not shown: it is damaged\n\
         after.png: shown to the user, 2360 x 1280\n"
    );
    let shown = host.shown.lock().expect("not poisoned");
    let [(pictures, false)] = &shown[..] else {
        panic!("they stand together: {shown:?}");
    };
    let told: Vec<_> = pictures
        .iter()
        .map(|it| (it.name.as_str(), it.caption.as_deref()))
        .collect();
    assert_eq!(
        told,
        [
            ("before.png", Some("The old one")),
            ("broken.png", None),
            ("after.png", None)
        ]
    );
}

#[tokio::test]
async fn two_pictures_that_cannot_be_compared_stand_side_by_side() {
    for alike in [true, false] {
        let host = Arc::new(Host {
            alike,
            ..host_with_pictures()
        });
        let words = [
            "show",
            "--compare",
            "out/before.png",
            "--caption=Before",
            "after.png",
        ];
        let (code, out, err) = ran(&host, &words).await;
        assert_eq!((code, err.as_str()), (0, ""));
        let said = out.contains(
            "\nshown side by side: to compare them, both pictures need the same proportions\n",
        );
        assert_eq!(said, !alike, "{out}");
    }
}

#[tokio::test]
async fn an_agent_reads_that_it_shows_nothing_and_no_file_is_opened() {
    let host = Arc::new(Host {
        alone: true,
        ..Host::default()
    });
    let (code, out, err) = ran(&host, &["show", "waits"]).await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(err, "image show: only the session\n");
}

#[tokio::test]
async fn a_line_for_the_user_that_is_wrong_says_how_it_goes() {
    let host = Arc::new(Host::default());
    let after = "-c goes after the picture that it is about";
    let two = "--compare takes two pictures, the one before and the one after";
    for (words, problem) in [
        (&[][..], "name a picture file"),
        (&["--compare", ""], "name a picture file"),
        (
            &["--region=1,1,1,1", "a"],
            "unknown option --region=1,1,1,1",
        ),
        (&["-c", "x", "a"], after),
        (&["a", "-c", "x", "-c", "y"], after),
        (&["a", "-c"], "-c needs a text"),
        (&["--compare", "a"], two),
        (&["a", "b", "c", "--compare"], two),
        (
            &["a", "b", "c", "d", "e"],
            "one call can show 4 pictures; show the others in another call",
        ),
    ] {
        let (code, out, err) = ran(&host, &[&["show"], words].concat()).await;
        assert_eq!((code, out.as_str()), (2, ""), "{words:?}");
        assert_eq!(
            err,
            format!("image show: {problem}\n{USAGE_OF_SHOW}"),
            "{words:?}"
        );
    }
    let dash = parse(&argv(&["show", "--", "-c", "-c", " "])).expect("it is a file");
    let Request::Show { pictures, .. } = dash else {
        panic!("it is for the user");
    };
    assert_eq!(
        (pictures[0].path.as_str(), &pictures[0].caption),
        ("-c", &None)
    );
}

#[tokio::test]
async fn it_asks_for_whom_a_picture_is() {
    let host = Arc::new(Host::default());
    for words in [&[][..], &["a.png"], &["--compare", "a", "b"]] {
        let (code, out, err) = ran(&host, words).await;
        assert_eq!((code, out.as_str()), (2, ""), "{words:?}");
        assert_eq!(
            err,
            "image: say `image view` to look at a picture yourself, or `image show` to show it \
             to the user\n"
        );
    }
}

#[tokio::test]
async fn a_line_that_is_wrong_says_how_it_goes() {
    let host = Arc::new(Host::default());
    for (words, problem) in [
        (&[][..], "name a picture file"),
        (&[""], "name a picture file"),
        (&["--large", "a"], "unknown option --large"),
        (&["--region"], "--region needs a value"),
        (
            &["--region", "1,2,3", "a"],
            "--region takes X,Y,WIDTH,HEIGHT in whole pixels, not 1,2,3",
        ),
        (
            &["--region", "-1,2,3,4", "a"],
            "--region takes X,Y,WIDTH,HEIGHT in whole pixels, not -1,2,3,4",
        ),
        (
            &["--region", "1,2,0,4", "a"],
            "--region needs a width and a height of at least 1",
        ),
        (
            &["--region=1,1,1,1", "--region=1,1,1,1", "a"],
            "--region can be given once",
        ),
        (
            &["--region", "1,1,1,1", "a", "b"],
            "--region takes one file",
        ),
        (
            &["a", "b", "c", "d", "e"],
            "one bash call can show 4 pictures; look at the others in another call",
        ),
    ] {
        let (code, out, err) = viewed(&host, words).await;
        assert_eq!((code, out.as_str()), (2, ""), "{words:?}");
        assert_eq!(
            err,
            format!("image view: {problem}\n{USAGE_OF_VIEW}"),
            "{words:?}"
        );
    }
    let dashes = parse(&argv(&["view", "--", "--region", "-"])).expect("they are files");
    let Request::View { paths, .. } = dashes else {
        panic!("it is for the model");
    };
    assert_eq!(paths, ["--region", "-"]);
}

#[test]
fn a_file_that_is_no_picture_is_named_for_what_it_is() {
    let mut cut = "é".repeat(600).into_bytes();
    cut.insert(0, b'a');
    for (bytes, what) in [
        (&b""[..], Some("the file is empty")),
        (
            b"<?xml version=\"1.0\"?><svg/>",
            Some("it is an SVG, so convert it to a PNG first"),
        ),
        (b"just words", Some("it is text, not a picture")),
        (&cut, Some("it is text, not a picture")),
        (b"ID3\x03...", Some("it is a recording, not a picture")),
        (
            b"BM\x00\xff",
            Some("it is not a PNG, JPEG, GIF, or WebP file, so convert it to a PNG first"),
        ),
        (
            b"BM\x00",
            Some("it is not a PNG, JPEG, GIF, or WebP file, so convert it to a PNG first"),
        ),
        (PNG, None),
    ] {
        assert_eq!(no_picture(bytes).as_deref(), what);
    }
}

#[tokio::test]
async fn it_only_touches_the_session() {
    let effect = ImageCommand.effect(&argv(&["a"])).await;
    assert_eq!(effect, CommandEffect::Session);
    assert!(ImageCommand.honors_read_only() && !ImageCommand.has_network());
    let spec = ImageCommand.spec();
    assert_eq!(spec.name, SPEC_NAME);
    assert!(spec.help.contains("--region"));
}
