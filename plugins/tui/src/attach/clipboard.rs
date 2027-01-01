//! The image on the clipboard, read with the operating system's own tool.
//!
//! A terminal hands over nothing usable when an image is pasted, so a key has it fetched. The
//! clipboard is read on that key press only, and nothing is written to disk.

use std::ffi::OsStr;
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use servo_agent_plugin_sdk::{
    Attachment, AttachmentError, AttachmentKind, MAX_ATTACHMENT_BYTES, Warning,
};
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;

use super::Refused;
use crate::clipboard::{Surroundings, explanation, found};

/// How long all of it may take. A tool that hangs is killed then.
const PATIENCE: Duration = Duration::from_secs(5);

/// The types that can be attached, the best first.
const TAKEN: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

const NAME_A_FILE: &str = "copy an image as PNG, or name a file with @path";
const TRY_AGAIN: &str = "try again, or name a file with @path";

/// Prints the clipboard's image as PNG in base64, or nothing when it holds none.
///
/// An app offers a TIFF more often than a PNG, so what is no PNG is turned into one here. A
/// file that was copied in the Finder comes with a picture of its icon, which is not what
/// anyone means to send.
const APPKIT: &str = r"
ObjC.import('AppKit');
function run() {
  const board = $.NSPasteboard.generalPasteboard;
  let png = board.dataForType('public.png');
  if (png.isNil() && board.dataForType('public.file-url').isNil()) {
    const types = ['public.tiff', 'public.jpeg', 'public.heic', 'com.compuserve.gif', 'org.webmproject.webp'];
    for (const type of types) {
      const data = board.dataForType(type);
      if (data.isNil()) continue;
      const image = $.NSBitmapImageRep.imageRepWithData(data);
      if (image.isNil()) continue;
      png = image.representationUsingTypeProperties(4, $.NSDictionary.dictionary);
      if (!png.isNil()) break;
    }
  }
  return png.isNil() ? '' : png.base64EncodedStringWithOptions(0).js;
}
";

/// The program that reads the clipboard here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Osascript,
    WlPaste,
    Xclip,
}

/// What a tool said about a question it was asked.
enum Said {
    Out(Vec<u8>),
    /// It ended with a failure, and this is the first line of why, as `: line`.
    Failed(String),
}

impl Tool {
    /// The one to use here, or why there is none.
    pub(crate) fn choose(here: &Surroundings<'_>) -> Result<Self, Warning> {
        if here.ssh {
            return Err(Warning::new(
                "The clipboard here is not the one you copied on",
                "copy the file to this machine and name it, as in @~/shot.png",
            ));
        }
        let tools = [
            (here.macos, Self::Osascript),
            (here.wayland, Self::WlPaste),
            (here.x11, Self::Xclip),
        ];
        let found = tools
            .into_iter()
            .find(|(applies, tool)| *applies && (here.has)(tool.program()));
        found.map(|(_, tool)| tool).ok_or_else(|| {
            Warning::new(
                "No clipboard tool was found",
                "install wl-clipboard or xclip, or name a file with @path",
            )
        })
    }

    fn program(self) -> &'static str {
        match self {
            Self::Osascript => "osascript",
            Self::WlPaste => "wl-paste",
            Self::Xclip => "xclip",
        }
    }

    /// Read the image, which is the `number`th that this terminal did.
    pub(crate) async fn image(self, number: u64) -> Result<Attachment, Warning> {
        let program = found(self.program());
        let program = program.map_err(|missing| self.failed(&format!(": {missing}")))?;
        self.image_from(program.as_os_str(), number, PATIENCE).await
    }

    /// [`Tool::image`], where `program` is run for it, with this much `patience`.
    async fn image_from(
        self,
        program: &OsStr,
        number: u64,
        patience: Duration,
    ) -> Result<Attachment, Warning> {
        let bytes = tokio::time::timeout(patience, self.bytes(program))
            .await
            .map_err(|_| {
                Warning::new(
                    format!(
                        "`{}` did not answer in {} seconds",
                        self.program(),
                        patience.as_secs()
                    ),
                    TRY_AGAIN,
                )
            })??;
        let extension = match AttachmentKind::sniff(&bytes) {
            Some(AttachmentKind::Png) => "png",
            Some(AttachmentKind::Jpeg) => "jpg",
            Some(AttachmentKind::Gif) => "gif",
            Some(AttachmentKind::Webp) => "webp",
            _ => return Err(no_image()),
        };
        let image = Attachment::new(&format!("pasted-{number}.{extension}"), bytes);
        match image.kind() {
            Ok(_) => Ok(image),
            Err(error @ AttachmentError::TooLarge { .. }) => {
                let refused = Refused::File(error);
                Err(Warning::new(refused.said(), refused.hint()))
            }
            Err(_) => Err(no_image()),
        }
    }

    async fn bytes(self, program: &OsStr) -> Result<Vec<u8>, Warning> {
        if self == Self::Osascript {
            let encoded = self
                .said(
                    self.ask(program, &["-l", "JavaScript", "-e", APPKIT])
                        .await?,
                )?
                .trim_ascii()
                .to_vec();
            return STANDARD
                .decode(encoded)
                .map_err(|_| self.failed(": it printed something else"));
        }
        // It fails as well when nothing was copied, and says so in words of its own.
        let Said::Out(offered) = self.ask(program, self.types()).await? else {
            return Err(no_image());
        };
        let offered = String::from_utf8_lossy(&offered).into_owned();
        let offers = |kind: &&str| offered.lines().any(|line| line.trim() == *kind);
        let Some(kind) = TAKEN.iter().copied().find(offers) else {
            let mut images = offered.lines().map(str::trim);
            return Err(match images.find(|kind| kind.starts_with("image/")) {
                Some(kind) => Warning::new(
                    format!(
                        "The clipboard image is {}, which cannot be attached",
                        servo_agent_plugin_sdk::display_safe(kind)
                    ),
                    NAME_A_FILE,
                ),
                None => no_image(),
            });
        };
        let image: &[&str] = match self {
            Self::Xclip => &["-selection", "clipboard", "-t", kind, "-o"],
            _ => &["--no-newline", "--type", kind],
        };
        self.said(self.ask(program, image).await?)
    }

    /// What has it list the types that the clipboard offers.
    fn types(self) -> &'static [&'static str] {
        match self {
            Self::Xclip => &["-selection", "clipboard", "-t", "TARGETS", "-o"],
            _ => &["--list-types"],
        }
    }

    fn said(self, said: Said) -> Result<Vec<u8>, Warning> {
        match said {
            Said::Out(out) => Ok(out),
            Said::Failed(why) => Err(self.failed(&why)),
        }
    }

    fn failed(self, why: &str) -> Warning {
        let program = self.program();
        Warning::new(
            format!("`{program}` could not read the clipboard{why}"),
            TRY_AGAIN,
        )
    }

    /// Run it with `args`, and keep what it prints up to a little more than the largest file.
    async fn ask(self, program: &OsStr, args: &[&str]) -> Result<Said, Warning> {
        let broke = |error: std::io::Error| self.failed(&format!(": {error}"));
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(broke)?;
        let mut stderr = child.stderr.take();
        let most = match self {
            // Three bytes are four characters, and a line break ends them.
            Self::Osascript => (MAX_ATTACHMENT_BYTES / 3 + 2) * 4 + 2,
            _ => MAX_ATTACHMENT_BYTES + 1,
        };
        let mut out = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            let read = stdout.take(most as u64).read_to_end(&mut out).await;
            read.map_err(broke)?;
        }
        if out.len() >= most {
            // It has more than can be attached, and is not waited for.
            if self == Self::Osascript {
                out.truncate(most / 4 * 4);
            }
            return Ok(Said::Out(out));
        }
        let status = child.wait().await.map_err(broke)?;
        Ok(match status.success() {
            true => Said::Out(out),
            false => Said::Failed(explanation(stderr.as_mut()).await),
        })
    }
}

fn no_image() -> Warning {
    Warning::new("The clipboard holds no image", NAME_A_FILE)
}

#[cfg(test)]
mod tests;
