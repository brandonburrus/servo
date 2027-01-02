//! The core-owned `image` command: look at picture files, and show them to the user.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    AttachmentKind, Command, CommandEffect, CommandIo, CommandSpec, Invocation, Picture,
    PictureRegion, PictureToShow, Result, ShownPicture, is_invisible,
};
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

use crate::dispatch::{LARGEST_PICTURE, MOST_PICTURES};

mod told;

pub(crate) use told::{Hears, is_known, names_picture};

pub(crate) const SPEC_NAME: &str = "image";
const SUMMARY: &str = "Look at picture files, such as a screenshot, a chart, or a mock, or show them to the user in the conversation.";
const USAGE_OF_VIEW: &str = "usage: image view [--region X,Y,WIDTH,HEIGHT] <path>...\n";
const USAGE_OF_SHOW: &str =
    "usage: image show [--compare] <path> [-c <caption>] [<path> [-c <caption>]]...\n";
const HELP: &str = "Usage: image view <path>...
       image view --region X,Y,WIDTH,HEIGHT <path>
       image show <path> [-c <caption>] [<path> [-c <caption>]]...
       image show --compare <before> [-c <caption>] <after> [-c <caption>]

`view` is for you: the pictures come with the result of the bash call, and one line for each
file says how large it is and at what size you see it.
`show` is for the user: the pictures stand in the conversation, side by side, and you do not
see them.

Both take up to 4 PNG, JPEG, GIF, or WebP files. Convert anything else, such as an SVG or a
PDF page, to a PNG first. They open the files that `cat` could open in the same call, and work
in a bash call of your own, not in a background job.

Options of view:
  --region X,Y,WIDTH,HEIGHT  See only this part of one picture, counted in the pixels of
                             the file from its top left corner.

  A picture with a side over 1,568 pixels is made smaller, which can make small text
  unreadable. Look at it once, then use --region for the part that matters. A GIF or WebP
  that moves shows its first frame. What a picture shows goes to the model provider as it
  is: nothing in it is redacted. It works only when your model takes pictures.

Options of show:
  -c, --caption <text>       Say in a few words what the picture before it shows. Plain text
                             on one line.
  --compare                  Lay two pictures over each other, with a slider that the user
                             drags between them. Use it for a before and an after of the same
                             view, taken at the same size. Where there is no slider, as in a
                             terminal, they stand side by side.

  Show a picture when the user asks to see something, or when it says more than words: a
  screen that you changed, a chart, a before and an after. Look at it with view first, when
  you can, so that you do not show a broken one. The user gets the whole picture, and keeps
  it when the file changes or is deleted. Run it right before the words that belong to it,
  and do not repeat the path in your reply.

  image show --compare before.png -c \"Before\" after.png -c \"After: the cards share the width\"

Exit codes: 0 when every picture is shown, 1 when one or more are not, 2 for bad usage.";

/// The `image` command, hosted in-process by the core plugin.
pub(crate) struct ImageCommand;

#[derive(Debug, PartialEq, Eq)]
enum Request {
    /// For the model.
    View {
        paths: Vec<String>,
        region: Option<PictureRegion>,
    },
    /// For the user.
    Show { pictures: Vec<Named>, compare: bool },
}

/// A picture for the user, and what it shows.
#[derive(Debug, PartialEq, Eq)]
struct Named {
    path: String,
    caption: Option<String>,
}

#[async_trait]
impl Command for ImageCommand {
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
        match parse(&invocation.argv) {
            Ok(Request::View { paths, region }) => view(&invocation, &mut io, &paths, region).await,
            Ok(Request::Show { pictures, compare }) => {
                show(&invocation, &mut io, pictures, compare).await
            }
            Err(problem) => {
                say(io.stderr(), &format!("{}\n", spelled(&problem.what))).await;
                say(io.stderr(), problem.usage).await;
                Ok(2)
            }
        }
    }
}

/// Show the model the files at `paths`, one after the other.
async fn view(
    invocation: &Invocation,
    io: &mut CommandIo,
    paths: &[String],
    region: Option<PictureRegion>,
) -> Result<i32> {
    if let Some(why) = io.picture_refusal() {
        say(io.stderr(), &format!("image view: {why}\n")).await;
        return Ok(1);
    }
    let mut code = 0;
    for path in paths {
        let viewed = tokio::select! {
            biased;
            () = invocation.cancel.cancelled() => return Ok(1),
            viewed = view_one(invocation, io, path, region) => viewed,
        };
        let told = viewed.unwrap_or_else(|why| {
            code = 1;
            not_shown(&why)
        });
        say(io.stdout(), &format!("{}: {told}\n", spelled(path))).await;
    }
    Ok(code)
}

/// Show the user `pictures` side by side, or laid over each other.
async fn show(
    invocation: &Invocation,
    io: &mut CommandIo,
    pictures: Vec<Named>,
    compare: bool,
) -> Result<i32> {
    if let Some(why) = io.show_refusal() {
        say(io.stderr(), &format!("image show: {why}\n")).await;
        return Ok(1);
    }
    let showing = async {
        let mut read = Vec::with_capacity(pictures.len());
        let mut whys = Vec::with_capacity(pictures.len());
        for Named { path, caption } in &pictures {
            let found = file_of(invocation, io, path).await;
            whys.push(found.map(|(name, bytes)| {
                let picture = PictureToShow::new(name, bytes);
                read.push(picture.with_caption(caption.clone()));
            }));
        }
        let asked = !read.is_empty();
        let shown = io.show(read, compare).await;
        let mut shown_ones = shown.pictures.into_iter();
        let told = whys.into_iter().map(|read| {
            read?;
            let nothing = || Err(servo_agent_plugin_sdk::Error::Other(NOTHING.to_owned()));
            shown_ones
                .next()
                .unwrap_or_else(nothing)
                .map_err(|error| error.message().to_owned())
        });
        let told: Vec<std::result::Result<(u32, u32), String>> = told.collect();
        (told, asked && shown.compared)
    };
    let (told, is_compared) = tokio::select! {
        biased;
        () = invocation.cancel.cancelled() => return Ok(1),
        done = showing => done,
    };
    let is_whole = told.iter().all(std::result::Result::is_ok);
    for (Named { path, .. }, one) in pictures.iter().zip(told) {
        let told = match one {
            Ok(size) => format!("shown to the user, {}", sized(size)),
            Err(why) => not_shown(&why),
        };
        say(io.stdout(), &format!("{}: {told}\n", spelled(path))).await;
    }
    if compare && is_whole && !is_compared {
        say(
            io.stdout(),
            "shown side by side: to compare them, both pictures need the same proportions\n",
        )
        .await;
    }
    Ok(i32::from(!is_whole))
}

fn not_shown(why: &str) -> String {
    format!("not shown: {}", spelled(why))
}

async fn say(to: &mut (dyn AsyncWrite + Send + Unpin), text: &str) {
    // Whoever stopped listening has no use for the rest either.
    let _ = to.write_all(text.as_bytes()).await;
}

/// What the host says when it says nothing about a picture.
const NOTHING: &str = "nothing came back";

/// The name and the bytes of the picture file at `path`, or why it is none.
async fn file_of(
    invocation: &Invocation,
    io: &mut CommandIo,
    path: &str,
) -> std::result::Result<(String, Vec<u8>), String> {
    let bytes = io
        .read_file(&invocation.cwd, path, LARGEST_PICTURE)
        .await
        .map_err(|error| error.message().to_owned())?;
    if let Some(what) = no_picture(&bytes) {
        return Err(what);
    }
    let name = std::path::Path::new(path).file_name();
    let name = name.map_or_else(|| path.into(), |name| name.to_string_lossy());
    Ok((name.into_owned(), bytes))
}

/// Show the model one file, and say what it sees or why it does not.
async fn view_one(
    invocation: &Invocation,
    io: &mut CommandIo,
    path: &str,
    region: Option<PictureRegion>,
) -> std::result::Result<String, String> {
    let (name, bytes) = file_of(invocation, io, path).await?;
    let mut picture = Picture::new(name, bytes);
    picture.region = region;
    let shown = io.pictures(vec![picture]).await.pop();
    shown
        .ok_or_else(|| NOTHING.to_owned())?
        .map(|shown| describe(&shown))
        .map_err(|error| error.message().to_owned())
}

fn sized((width, height): (u32, u32)) -> String {
    format!("{width} x {height}")
}

fn describe(shown: &ShownPicture) -> String {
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

/// What is wrong with a call, and the usage that it missed.
#[derive(Debug, PartialEq, Eq)]
struct Misuse {
    what: String,
    usage: &'static str,
}

fn parse(argv: &[String]) -> std::result::Result<Request, Misuse> {
    let about = |name: &'static str, usage| {
        move |what: String| Misuse {
            what: format!("image {name}: {what}"),
            usage,
        }
    };
    match argv.split_first() {
        Some((first, rest)) if first == "view" => {
            view_of(rest).map_err(about("view", USAGE_OF_VIEW))
        }
        Some((first, rest)) if first == "show" => {
            show_of(rest).map_err(about("show", USAGE_OF_SHOW))
        }
        _ => Err(Misuse {
            what: "image: say `image view` to look at a picture yourself, or `image show` to show it to the user".to_owned(),
            usage: "",
        }),
    }
}

fn view_of(argv: &[String]) -> std::result::Result<Request, String> {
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
    Ok(Request::View { paths, region })
}

fn show_of(argv: &[String]) -> std::result::Result<Request, String> {
    let mut pictures: Vec<Named> = Vec::new();
    let mut compare = false;
    let mut words = argv.iter();
    let mut is_path_next = false;
    while let Some(word) = words.next() {
        let mut caption = None;
        match word.as_str() {
            word if is_path_next || !word.starts_with('-') || word.len() == 1 => {
                // After `--`, options of a picture still go after it.
                is_path_next = false;
                pictures.push(Named {
                    path: word.to_owned(),
                    caption: None,
                });
            }
            "--" => is_path_next = true,
            "--compare" => compare = true,
            "-c" | "--caption" => {
                caption = Some(
                    words
                        .next()
                        .ok_or_else(|| format!("{word} needs a text"))?
                        .as_str(),
                );
            }
            option if option.starts_with("--caption=") => {
                caption = Some(&option["--caption=".len()..]);
            }
            option => return Err(format!("unknown option {option}")),
        }
        if let Some(caption) = caption {
            let about = pictures.last_mut().filter(|it| it.caption.is_none());
            let about = about.ok_or("-c goes after the picture that it is about")?;
            about.caption = Some(on_one_line(caption));
        }
    }
    if pictures.is_empty() || pictures.iter().any(|it| it.path.is_empty()) {
        return Err("name a picture file".to_owned());
    }
    if compare && pictures.len() != 2 {
        return Err("--compare takes two pictures, the one before and the one after".to_owned());
    }
    if pictures.len() > MOST_PICTURES {
        return Err(format!(
            "one call can show {MOST_PICTURES} pictures; show the others in another call"
        ));
    }
    for it in &mut pictures {
        it.caption = it.caption.take().filter(|caption| !caption.is_empty());
    }
    Ok(Request::Show { pictures, compare })
}

fn on_one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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
