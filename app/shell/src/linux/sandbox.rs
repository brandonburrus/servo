//! WebKit's sandbox, in which the page runs. Tauri leaves it off on Linux and has no setting for it, so WebKit is
//! told through its environment, and the app looks itself whether it worked.

use std::{
    fs,
    os::unix::process::CommandExt as _,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

/// Turns it on, for every process of WebKit.
const ON: &str = "WEBKIT_FORCE_SANDBOX";
/// What would turn it off again, or let another program into the page.
const NOT: [&str; 4] = [
    "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS",
    "WEBKIT_ENABLE_DEBUG_PERMISSIONS_IN_SANDBOX",
    "WEBKIT_INSPECTOR_SERVER",
    "WEBKIT_INSPECTOR_HTTP_SERVER",
];

/// Says to the app that it was started before, and its page had no sandbox.
const LACKS: &str = "SERVO_APP_LACKS_SANDBOX";

/// A process can't change its own environment safely once it runs, so the app starts itself once more with it.
pub fn begin() -> Result<(), String> {
    if fs::metadata("/proc/self").is_ok_and(|it| std::os::unix::fs::MetadataExt::uid(&it) == 0) {
        return Err("Servo's app does not run as root. Start it as yourself".into());
    }
    if std::env::var_os(LACKS).is_some() {
        return Err(MISSING.into());
    }
    let is_on = std::env::var_os(ON).is_some_and(|it| it == "1");
    if is_on && NOT.iter().all(|it| std::env::var_os(it).is_none()) {
        return can();
    }
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut again = Command::new(program);
    again.args(std::env::args_os().skip(1)).env(ON, "1");
    for it in NOT {
        again.env_remove(it);
    }
    Err(format!("The app did not start: {}", again.exec()))
}

pub const MISSING: &str = "Servo's app did not start, because this system does not let it put its page in a sandbox. \
    The app needs bubblewrap, and a system that lets it make user namespaces.";

/// WebKit ends the whole app without a word when it can't make its sandbox, so this tries one first.
fn can() -> Result<(), String> {
    let tried = Command::new("bwrap")
        .args([
            "--unshare-user",
            "--unshare-pid",
            "--ro-bind",
            "/",
            "/",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "true",
        ])
        .output();
    match tried {
        Ok(it) if it.status.success() => Ok(()),
        Ok(it) => Err(format!(
            "{MISSING}\n\n{}",
            String::from_utf8_lossy(&it.stderr).trim()
        )),
        Err(_) => Err(MISSING.into()),
    }
}

/// How long the page's process may take to be there. The page itself asks, so it is.
const COMES: Duration = Duration::from_secs(5);

/// Whether the process that runs the page is in a sandbox. That is so when it has users of its own.
pub fn holds() -> bool {
    let own = users(std::process::id());
    let begun = Instant::now();
    loop {
        let pages = pages();
        if !pages.is_empty() {
            return own.is_some() && pages.iter().all(|it| users(*it) != own);
        }
        if begun.elapsed() > COMES {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Take the place of the app, whose page and `servo rpc` end with that at once, and say what is missing.
pub fn replace() -> ! {
    let program = std::env::current_exe().unwrap_or_default();
    let error = Command::new(program).env(LACKS, "1").exec();
    eprintln!("{MISSING}\n\n{error}");
    std::process::exit(2);
}

/// The namespace of users that a process is in. Who may not read it is not in a sandbox of this app's.
fn users(process: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{process}/ns/user")).ok()
}

/// The processes below this one that run a page.
fn pages() -> Vec<u32> {
    let mut left = vec![std::process::id()];
    let mut found = Vec::new();
    while let Some(process) = left.pop() {
        let program = fs::read(format!("/proc/{process}/cmdline")).unwrap_or_default();
        let program = program.split(|it| *it == 0).next().unwrap_or_default();
        if Path::new(&*String::from_utf8_lossy(program)).ends_with("WebKitWebProcess") {
            found.push(process);
        }
        for thread in fs::read_dir(format!("/proc/{process}/task"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let children = fs::read_to_string(thread.path().join("children")).unwrap_or_default();
            left.extend(
                children
                    .split_whitespace()
                    .filter_map(|it| it.parse::<u32>().ok()),
            );
        }
    }
    found
}
