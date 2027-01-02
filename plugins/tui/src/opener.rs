//! Opening a web page in the browser of the machine the person is sitting at.

use std::process::Stdio;
use std::time::Duration;

use servo_agent_plugin_sdk::helpers::program::Missing;
use servo_agent_plugin_sdk::{AttachmentKind, BLOBS_DIR};
use tokio::process::Command;

use crate::clipboard::{Surroundings, command, on_path};

/// How long a program that fails is given to do so. One that is still there after that is
/// the browser, or waits for it.
const FAILS_WITHIN: Duration = Duration::from_secs(2);

/// Open `url`, which has to be an `https` address, in the browser of whoever sits here.
///
/// # Errors
///
/// When there is none, such as over `ssh`, or it does not start.
#[cfg_attr(test, allow(dead_code))]
pub async fn open(url: &str) -> Result<(), String> {
    let program = program(url, &Surroundings::read(&on_path))?;
    let failed = |missing: Missing| format!("The browser couldn't be opened: {missing}");
    start(program, command(program).map_err(failed)?, url).await
}

/// Open the picture in the file `path` in the program that the machine has for pictures.
///
/// # Errors
///
/// When there is none, such as over `ssh`, or it does not start.
#[cfg_attr(test, allow(dead_code))]
pub(crate) async fn open_picture(path: &std::path::Path) -> Result<(), String> {
    let name = path.display().to_string();
    if !path.is_absolute() || !is_picture(path) {
        return Err(format!("{name} is no picture to open"));
    }
    let program = opener(&Surroundings::read(&on_path));
    let Some(program) = program else {
        return Err(format!("No picture can be opened from here. It is {name}"));
    };
    let failed = |why: String| format!("The picture couldn't be opened: {why}");
    let command = command(program).map_err(|missing| failed(missing.to_string()))?;
    run(program, command, &name).await.map_err(failed)
}

/// The folder beside the blobs of a session with the pictures of it that were opened.
const OPENED_DIR: &str = "opened";

/// The picture at `path` under a name that says what it is. What a session keeps is called
/// by its hash, and no program for pictures opens that. The copy goes with the session.
pub(crate) fn with_ending(path: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let blobs = path.parent().filter(|it| it.ends_with(BLOBS_DIR));
    let (Some(session), None) = (blobs.and_then(|it| it.parent()), path.extension()) else {
        return Ok(path.to_owned());
    };
    let failed = |error: std::io::Error| format!("The picture couldn't be opened: {error}");
    let bytes = std::fs::read(path).map_err(failed)?;
    let ending = match AttachmentKind::sniff(&bytes) {
        Some(AttachmentKind::Png) => "png",
        Some(AttachmentKind::Jpeg) => "jpg",
        Some(AttachmentKind::Gif) => "gif",
        Some(AttachmentKind::Webp) => "webp",
        _ => return Err("This is no picture to open".to_owned()),
    };
    let folder = session.join(OPENED_DIR);
    std::fs::create_dir_all(&folder).map_err(failed)?;
    let name = path.file_name().unwrap_or_default();
    let copy = folder.join(name).with_extension(ending);
    std::fs::write(&copy, bytes).map_err(failed)?;
    Ok(copy)
}

/// Whether the file's name ends as that of a picture, so that nothing else runs for it.
fn is_picture(path: &std::path::Path) -> bool {
    let ending = path.extension().and_then(|ending| ending.to_str());
    let ending = ending.map(str::to_ascii_lowercase);
    matches!(
        ending.as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp")
    )
}

/// The program that opens things here. Over `ssh` it would open where nobody sits.
fn opener(here: &Surroundings<'_>) -> Option<&'static str> {
    let program = if here.macos { "open" } else { "xdg-open" };
    (!here.ssh && (here.has)(program)).then_some(program)
}

/// What opens `url` from here.
fn program(url: &str, here: &Surroundings<'_>) -> Result<&'static str, String> {
    let plain = |byte: u8| byte.is_ascii_graphic();
    if !url.starts_with("https://") || !url.bytes().all(plain) {
        return Err("This is no address to open in a browser".to_owned());
    }
    opener(here).ok_or_else(|| {
        format!(
            "No browser can be opened from here. Open {} yourself",
            url.trim_start_matches("https://")
        )
    })
}

async fn start(program: &str, command: Command, url: &str) -> Result<(), String> {
    let failed = |why: String| format!("The browser couldn't be opened: {why}");
    run(program, command, url).await.map_err(failed)
}

async fn run(program: &str, mut command: Command, what: &str) -> Result<(), String> {
    let mut child = command
        .arg(what)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // What opens is not to end with a key for the terminal.
        .process_group(0)
        .spawn()
        .map_err(|error| error.to_string())?;
    match tokio::time::timeout(FAILS_WITHIN, child.wait()).await {
        Ok(Ok(status)) if !status.success() => Err(format!("{program}: {status}")),
        Ok(Err(error)) => Err(error.to_string()),
        Ok(Ok(_)) | Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here<'a>(macos: bool, ssh: bool, has: &'a dyn Fn(&str) -> bool) -> Surroundings<'a> {
        Surroundings {
            macos,
            ssh,
            wayland: false,
            x11: false,
            has,
        }
    }

    #[test]
    fn a_page_opens_with_the_program_of_the_machine() {
        let url = "https://github.com/login/device";
        let (all, none) = (|_: &str| true, |_: &str| false);
        assert_eq!(program(url, &here(true, false, &all)), Ok("open"));
        assert_eq!(program(url, &here(false, false, &all)), Ok("xdg-open"));
        for away in [here(true, true, &all), here(false, false, &none)] {
            let why = program(url, &away).expect_err("nothing opens it");
            assert!(
                why.contains("Open github.com/login/device yourself"),
                "{why}"
            );
        }
    }

    #[test]
    fn what_a_session_keeps_is_opened_under_a_name_that_says_what_it_is() {
        let session = tempfile::tempdir().expect("a folder");
        let blobs = session.path().join(BLOBS_DIR);
        std::fs::create_dir(&blobs).expect("a folder");
        let (kept, text) = (blobs.join("ab12"), blobs.join("cd34"));
        std::fs::write(&kept, b"\x89PNG\r\n\x1a\nrest").expect("a file");
        std::fs::write(&text, "no picture").expect("a file");

        let named = with_ending(&kept).expect("a picture");
        assert_eq!(named, session.path().join("opened/ab12.png"));
        assert!(is_picture(&named));
        assert_eq!(std::fs::read(&named).ok(), std::fs::read(&kept).ok());
        assert!(with_ending(&text).is_err());
        let own = session.path().join("shot.png");
        assert_eq!(with_ending(&own), Ok(own.clone()), "it has its ending");
    }

    #[test]
    fn only_a_web_address_is_opened() {
        let all = |_: &str| true;
        for url in [
            "http://a.dev",
            "file:///etc/passwd",
            "-a",
            "https://a.dev/ b",
            "",
        ] {
            assert!(program(url, &here(true, false, &all)).is_err(), "{url}");
        }
    }

    #[tokio::test]
    async fn a_program_that_fails_says_so() {
        let start = |program| start(program, Command::new(program), "https://a.dev");
        assert_eq!(start("true").await, Ok(()));
        let why = start("false").await.expect_err("it fails");
        assert!(why.starts_with("The browser couldn't be opened"), "{why}");
        assert!(start("/no/such/program").await.is_err());
    }
}
