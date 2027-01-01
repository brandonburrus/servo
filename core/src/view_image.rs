//! The core-owned `view-image` command: show the model picture files.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    AttachmentKind, Command, CommandEffect, CommandIo, CommandSpec, Invocation, Picture,
    PictureRegion, Result, ShownPicture, is_invisible,
};
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

use crate::dispatch::{LARGEST_PICTURE, MOST_PICTURES};

mod told;

pub(crate) use told::{NOTE, is_known, names_picture};

pub(crate) const SPEC_NAME: &str = "view-image";
const SUMMARY: &str = "Look at picture files, such as a screenshot, a chart, or a mock. The pictures come with the command's result.";
const USAGE: &str = "usage: view-image [--region X,Y,WIDTH,HEIGHT] <path>...\n";
const HELP: &str = "Usage: view-image <path>...
       view-image --region X,Y,WIDTH,HEIGHT <path>

Look at up to 4 PNG, JPEG, GIF, or WebP files. The pictures come with the result of the
bash call, and one line for each file says how large it is and at what size you see it.

Options:
  --region X,Y,WIDTH,HEIGHT  See only this part of one picture, counted in the pixels of
                             the file from its top left corner.

A picture with a side over 1,568 pixels is made smaller, which can make small text
unreadable. Look at it once, then use --region for the part that matters.

A GIF or WebP that moves shows its first frame. Convert anything else, such as an SVG or a
PDF page, to a PNG first. One bash call can show 4 pictures.

It opens the files that `cat` could open in the same call. What a picture shows goes to the
model provider as it is: nothing in it is redacted.

It works in a bash call of your own, not in a background job, and only when your model takes
pictures.

Exit codes: 0 when every picture is shown, 1 when one or more are not, 2 for bad usage.";

/// The `view-image` command, hosted in-process by the core plugin.
pub(crate) struct ViewImage;

#[derive(Debug, PartialEq, Eq)]
struct Request {
    paths: Vec<String>,
    region: Option<PictureRegion>,
}

#[async_trait]
impl Command for ViewImage {
    fn spec(&self) -> CommandSpec {
        // The model hears of it once there is a picture.
        CommandSpec::new(SPEC_NAME, SUMMARY, HELP).unlisted()
    }

    /// It adds to the conversation and changes nothing else. What it reads is held to the
    /// file rules.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    fn honors_read_only(&self) -> bool {
        true
    }

    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let text = format!("{SPEC_NAME}: {}\n{USAGE}", spelled(&problem));
                say(io.stderr(), &text).await;
                return Ok(2);
            }
        };
        if let Some(why) = io.picture_refusal() {
            say(io.stderr(), &format!("{SPEC_NAME}: {why}\n")).await;
            return Ok(1);
        }
        let mut code = 0;
        for path in &request.paths {
            let shown = tokio::select! {
                biased;
                () = invocation.cancel.cancelled() => return Ok(1),
                shown = show(&invocation, &mut io, path, request.region) => shown,
            };
            let told = shown.unwrap_or_else(|why| {
                code = 1;
                format!("not shown: {}", spelled(&why))
            });
            say(io.stdout(), &format!("{}: {told}\n", spelled(path))).await;
        }
        Ok(code)
    }
}

async fn say(to: &mut (dyn AsyncWrite + Send + Unpin), text: &str) {
    // Whoever stopped listening has no use for the rest either.
    let _ = to.write_all(text.as_bytes()).await;
}

/// Show the model one file, and say what it sees or why it does not.
async fn show(
    invocation: &Invocation,
    io: &mut CommandIo,
    path: &str,
    region: Option<PictureRegion>,
) -> std::result::Result<String, String> {
    let told = |error: servo_agent_plugin_sdk::Error| error.message().to_owned();
    let bytes = io
        .read_file(&invocation.cwd, path, LARGEST_PICTURE)
        .await
        .map_err(told)?;
    if let Some(what) = no_picture(&bytes) {
        return Err(what);
    }
    let name = std::path::Path::new(path)
        .file_name()
        .map_or_else(|| path.into(), |name| name.to_string_lossy());
    let mut picture = Picture::new(name, bytes);
    picture.region = region;
    let shown = io.pictures(vec![picture]).await.pop();
    shown
        .unwrap_or_else(|| {
            Err(servo_agent_plugin_sdk::Error::Other(
                "nothing came back".to_owned(),
            ))
        })
        .map(|shown| describe(&shown))
        .map_err(told)
}

fn describe(shown: &ShownPicture) -> String {
    let sized = |(width, height): (u32, u32)| format!("{width} x {height}");
    let mut text = sized(shown.size);
    let mut from = shown.size;
    if let Some(part) = shown.region {
        from = (part.width, part.height);
        text.push_str(&format!(
            ", region {},{},{},{}",
            part.x, part.y, part.width, part.height
        ));
    }
    if shown.shown != from {
        text.push_str(&format!(", shown at {}", sized(shown.shown)));
    }
    text
}

/// What a file is that is no picture, and what to do about it.
fn no_picture(bytes: &[u8]) -> Option<String> {
    let convert = |what: &str| Some(format!("it is {what}, so convert it to a PNG first"));
    match AttachmentKind::sniff(bytes) {
        Some(kind) if kind.media_type().starts_with("image/") => None,
        Some(AttachmentKind::Pdf) => convert("a PDF"),
        Some(_) => Some("it is a recording, not a picture".to_owned()),
        None if bytes.is_empty() => Some("the file is empty".to_owned()),
        None => {
            let start = &bytes[..bytes.len().min(1024)];
            // The end can be in the middle of a character.
            let text = match std::str::from_utf8(start) {
                Ok(text) => Some(text),
                Err(error) if error.error_len().is_none() => {
                    std::str::from_utf8(&start[..error.valid_up_to()]).ok()
                }
                Err(_) => None,
            };
            match text.filter(|text| !text.contains('\0')) {
                Some(text) if text.contains("<svg") => convert("an SVG"),
                Some(_) => Some("it is text, not a picture".to_owned()),
                None => Some(
                    "it is not a PNG, JPEG, GIF, or WebP file, so convert it to a PNG first"
                        .to_owned(),
                ),
            }
        }
    }
}

/// `text` with what would break its line, or could not be seen in it, spelled out.
fn spelled(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || is_invisible(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let mut region = None;
    let mut paths = Vec::new();
    let mut words = argv.iter();
    let mut set = |text: &str| {
        if region.replace(region_of(text)?).is_some() {
            return Err("--region can be given once".to_owned());
        }
        Ok(())
    };
    while let Some(word) = words.next() {
        match word.as_str() {
            "--" => {
                paths.extend(words.by_ref().cloned());
            }
            "--region" => set(words.next().ok_or("--region needs a value")?)?,
            option if option.starts_with("--region=") => set(&option["--region=".len()..])?,
            option if option.starts_with('-') && option.len() > 1 => {
                return Err(format!("unknown option {option}"));
            }
            _ => paths.push(word.clone()),
        }
    }
    if paths.is_empty() || paths.iter().any(String::is_empty) {
        return Err("name a picture file".to_owned());
    }
    if paths.len() > MOST_PICTURES {
        return Err(format!(
            "one bash call can show {MOST_PICTURES} pictures; look at the others in another call"
        ));
    }
    if region.is_some() && paths.len() > 1 {
        return Err("--region takes one file".to_owned());
    }
    Ok(Request { paths, region })
}

fn region_of(text: &str) -> std::result::Result<PictureRegion, String> {
    let wrong = || format!("--region takes X,Y,WIDTH,HEIGHT in whole pixels, not {text}");
    let numbers = text
        .split(',')
        .map(|number| number.trim().parse::<u32>())
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| wrong())?;
    let [x, y, width, height] = numbers[..] else {
        return Err(wrong());
    };
    if width == 0 || height == 0 {
        return Err("--region needs a width and a height of at least 1".to_owned());
    }
    Ok(PictureRegion::new(x, y, width, height))
}

#[cfg(test)]
mod tests;
