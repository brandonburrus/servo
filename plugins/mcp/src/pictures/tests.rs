use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::{Error, PictureHost, ShownPicture};

use super::*;
use crate::testing::capture::Capture;
use crate::{render, resources};

/// A model that sees as many pictures as there are places, or none and why.
struct Eyes {
    refuses: Option<&'static str>,
    seen: Mutex<Vec<Picture>>,
}

const PLACES: usize = 4;

#[async_trait]
impl PictureHost for Eyes {
    fn refusal(&self) -> Option<String> {
        self.refuses.map(str::to_owned)
    }

    async fn pictures(
        &self,
        pictures: Vec<Picture>,
    ) -> Vec<servo_agent_plugin_sdk::Result<ShownPicture>> {
        let mut seen = self.seen.lock().expect("not poisoned");
        let take = |picture: Picture| {
            if seen.len() == PLACES {
                return Err(Error::Invalid("there is no\nplace".to_owned()));
            }
            if picture.bytes == b"broken" {
                return Err(Error::Invalid("it could not be decoded".to_owned()));
            }
            seen.push(picture);
            Ok(ShownPicture::new(seen.len(), (1, 1), (1, 1)))
        };
        pictures.into_iter().map(take).collect()
    }
}

fn eyes(refuses: Option<&'static str>) -> (Arc<Eyes>, CommandIo) {
    let eyes = Arc::new(Eyes {
        refuses,
        seen: Mutex::default(),
    });
    let io = CommandIo::new(Capture::default(), Capture::default())
        .with_picture_host(Arc::clone(&eyes) as _);
    (eyes, io)
}

fn image(data: &[u8]) -> ContentBlock {
    ContentBlock::image(STANDARD.encode(data), "image/png")
}

fn blob(data: &[u8], mime_type: &str) -> ResourceContents {
    ResourceContents::blob(STANDARD.encode(data), "file:///it").with_mime_type(mime_type)
}

#[tokio::test]
async fn the_model_sees_the_pictures_of_a_result_in_their_order_and_reads_which_is_which() {
    let result = CallToolResult::success(vec![
        ContentBlock::text("two views"),
        image(b"one"),
        image(b"broken"),
        ContentBlock::resource(blob(b"two", "IMAGE/webp")),
        ContentBlock::resource(blob(b"sheet", "application/pdf")),
        image(b"three"),
        image(b"four"),
        image(b"five"),
    ]);
    let (eyes, mut io) = eyes(None);

    let seen = show(of_result(&result), &mut io).await;

    let bytes: Vec<_> = eyes
        .seen
        .lock()
        .expect("not poisoned")
        .iter()
        .map(|picture| picture.bytes.clone())
        .collect();
    assert_eq!(bytes, [&b"one"[..], b"two", b"three", b"four"]);
    let printed = render::result(&result, &seen);
    assert_eq!(printed.exit_code, 0);
    let mut lines = printed.stdout.lines();
    assert_eq!(lines.next(), Some("two views"));
    let lines: Vec<serde_json::Value> = lines
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect();
    assert_eq!(
        lines[0],
        json!({ "type": "image", "mimeType": "image/png", "data": "<3 bytes elided>", "picture": 1 })
    );
    assert_eq!(lines[1]["not_shown"], "it could not be decoded");
    assert_eq!(lines[1].get("picture"), None);
    assert_eq!(lines[2]["picture"], 2);
    assert_eq!(lines[2]["blob"], "<3 bytes elided>");
    let sheet = &lines[3];
    assert!(sheet.get("picture").or(sheet.get("not_shown")).is_none());
    assert_eq!(
        (&lines[4]["picture"], &lines[5]["picture"]),
        (&json!(3), &json!(4))
    );
    assert_eq!(lines[6]["not_shown"], "there is no place", "on one line");
}

#[tokio::test]
async fn a_tool_that_failed_shows_its_pictures_too() {
    let result = CallToolResult::error(vec![image(b"why")]);
    let (_, mut io) = eyes(None);
    let seen = show(of_result(&result), &mut io).await;
    let printed = render::result(&result, &seen);
    assert_eq!((printed.exit_code, printed.stdout.as_str()), (1, ""));
    assert!(
        printed.stderr.contains("\"picture\":1"),
        "{}",
        printed.stderr
    );
}

#[tokio::test]
async fn what_cannot_be_a_picture_or_cannot_be_seen_says_why() {
    let bad = CallToolResult::success(vec![ContentBlock::image("not base64!", "image/png")]);
    let (_, mut io) = eyes(None);
    assert_eq!(
        show(of_result(&bad), &mut io).await,
        [Seen::Not("it is not valid base64".to_owned())]
    );
    let large = "A".repeat((LARGEST / 3 + 1) * 4);
    let large = CallToolResult::success(vec![ContentBlock::image(large, "image/png")]);
    assert_eq!(
        show(of_result(&large), &mut io).await,
        [Seen::Not("it is over 32 MiB".to_owned())]
    );
    let (blind, mut io) = eyes(Some("model m takes no image input"));
    let one = CallToolResult::success(vec![image(b"one")]);
    assert_eq!(
        show(of_result(&one), &mut io).await,
        [Seen::Not("model m takes no image input".to_owned())]
    );
    assert!(blind.seen.lock().expect("not poisoned").is_empty());
}

#[tokio::test]
async fn a_resource_that_is_read_says_which_picture_it_is() {
    let contents = [
        blob(b"one", "image/png"),
        blob(b"sheet", "application/pdf"),
        blob(b"broken", "image/png"),
    ];
    let (_, mut io) = eyes(None);
    let seen = show(of_contents(&contents), &mut io).await;
    assert_eq!(
        resources::text(&contents, &seen),
        "[image/png, 3 bytes, picture 1]\n\n\
         [application/pdf, 5 bytes, not read]\n\n\
         [image/png, 6 bytes, not shown: it could not be decoded]"
    );
}
