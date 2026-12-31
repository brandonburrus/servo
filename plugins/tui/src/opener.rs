//! Opening a web page in the browser of the machine the person is sitting at.

use std::process::Stdio;
use std::time::Duration;

use servo_agent_sdk::helpers::program::Missing;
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

/// What opens `url` from here.
fn program(url: &str, here: &Surroundings<'_>) -> Result<&'static str, String> {
    let plain = |byte: u8| byte.is_ascii_graphic();
    if !url.starts_with("https://") || !url.bytes().all(plain) {
        return Err("This is no address to open in a browser".to_owned());
    }
    let program = if here.macos { "open" } else { "xdg-open" };
    // Over `ssh` it would open where nobody sits.
    match !here.ssh && (here.has)(program) {
        true => Ok(program),
        false => Err(format!(
            "No browser can be opened from here. Open {} yourself",
            url.trim_start_matches("https://")
        )),
    }
}

async fn start(program: &str, mut command: Command, url: &str) -> Result<(), String> {
    let failed = |why: String| format!("The browser couldn't be opened: {why}");
    let mut child = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // The browser is not to end with a key for the terminal.
        .process_group(0)
        .spawn()
        .map_err(|error| failed(error.to_string()))?;
    match tokio::time::timeout(FAILS_WITHIN, child.wait()).await {
        Ok(Ok(status)) if !status.success() => Err(failed(format!("{program}: {status}"))),
        Ok(Err(error)) => Err(failed(error.to_string())),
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
