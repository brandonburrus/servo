//! `servo app`: the app for the desktop, opened on the current folder.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::args::Fail;

/// The `identifier` in `app/shell/tauri.conf.json`, by which macOS finds the app wherever it is.
const ID: &str = "dev.getservo.mac";

/// What the Linux package calls the app.
const ON_LINUX: &str = "servo-app";

pub(crate) fn run() -> Result<u8, Fail> {
    let folder = std::env::current_dir().map_err(|error| {
        Fail::new(
            format!("the current folder cannot be read: {error}"),
            "change to a folder that exists",
        )
    })?;
    // Through a link, such as one in ~/.local/bin, it is still the servo of that app.
    let own = std::env::current_exe().and_then(std::fs::canonicalize);
    if cfg!(not(target_os = "macos")) {
        return on_linux(own.ok().as_deref(), &folder);
    }
    let app = own.ok().and_then(|own| around(&own));
    let opened = opening(app.as_deref(), &folder)
        .output()
        .map_err(|error| failure(&error.to_string()))?;
    if opened.status.success() {
        return Ok(0);
    }
    Err(failure(&String::from_utf8_lossy(&opened.stderr)))
}

/// The app finds the one that runs by itself, and hands it the folder.
fn on_linux(own: Option<&Path>, folder: &Path) -> Result<u8, Fail> {
    let set = |name| std::env::var_os(name).is_some_and(|it| !it.is_empty());
    if !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return Err(Fail::new(
            "the Servo app needs a desktop, and this terminal has none",
            "servo opens a session here, and servo web shows Servo in a browser",
        ));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(app) = installed(own, &path) else {
        return Err(Fail::new(
            "the Servo app is not on this computer",
            "it has no download; task linux:package makes it in a checkout of Servo",
        ));
    };
    // In a group of its own it goes on after Ctrl+C, and when the terminal closes.
    Command::new(&app)
        .process_group(0)
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            Fail::new(
                format!("{} does not start: {error}", app.display()),
                "install the Servo app again",
            )
        })?;
    Ok(0)
}

/// The app of the same package as this `servo`, or else the first on `PATH`.
fn installed(own: Option<&Path>, path: &OsStr) -> Option<PathBuf> {
    let beside = own.and_then(Path::parent).map(Path::to_owned);
    // A relative folder could be one of the project's, with a program of its own by this name.
    let others = std::env::split_paths(path).filter(|it| it.is_absolute());
    beside
        .into_iter()
        .chain(others)
        .map(|it| it.join(ON_LINUX))
        .find(|it| it.is_file())
}

/// The app that carries this `servo`, as `Servo.app/Contents/Helpers/servo`.
fn around(own: &Path) -> Option<PathBuf> {
    let helpers = own.parent()?;
    let app = helpers.parent()?.parent()?;
    let is_app = helpers.ends_with("Contents/Helpers") && app.extension()? == "app";
    is_app.then(|| app.to_owned())
}

/// macOS starts the app or finds the one that runs, and hands it the folder.
fn opening(app: Option<&Path>, folder: &Path) -> Command {
    let mut open = Command::new("/usr/bin/open");
    match app {
        Some(app) => open.arg("-a").arg(app),
        None => open.args(["-b", ID]),
    };
    open.arg(folder);
    open
}

/// What `open` said, which names the identifier when no app has it.
fn failure(said: &str) -> Fail {
    if said.contains("bundle identifier") {
        return Fail::new(
            "the Servo app is not on this Mac",
            "it has no download; task mac:build makes it in a checkout of Servo",
        );
    }
    Fail::new(
        format!("macOS did not open the Servo app: {}", said.trim()),
        "open it from the Finder, and choose the folder with File > Open Folder",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servo_in_an_app_opens_that_app() {
        let app = around(Path::new(
            "/Users/sam/My Apps/Servo.app/Contents/Helpers/servo",
        ));
        assert_eq!(
            app.as_deref(),
            Some(Path::new("/Users/sam/My Apps/Servo.app"))
        );
        assert_eq!(around(Path::new("/Users/sam/.local/bin/servo")), None);
        assert_eq!(around(Path::new("/x/Contents/Helpers/servo")), None);
        assert_eq!(around(Path::new("servo")), None);
    }

    #[test]
    fn the_folder_is_one_word_for_macos() {
        let words = |open: Command| -> Vec<_> {
            open.get_args()
                .map(|it| it.to_string_lossy().into_owned())
                .collect()
        };
        let folder = Path::new("/Users/sam/a b");
        assert_eq!(
            words(opening(None, folder)),
            ["-b", "dev.getservo.mac", "/Users/sam/a b"]
        );
        assert_eq!(
            words(opening(Some(Path::new("/A/Servo.app")), folder)),
            ["-a", "/A/Servo.app", "/Users/sam/a b"]
        );
    }

    #[test]
    fn the_app_is_found_by_the_name_it_is_built_with() {
        let config = concat!(env!("CARGO_MANIFEST_DIR"), "/../app/shell/tauri.conf.json");
        let built = std::fs::read_to_string(config).expect("the app's config");
        assert!(built.contains(&format!("\"identifier\": \"{ID}\"")));
    }

    #[test]
    fn a_mac_without_the_app_is_told_so() {
        let said = "LSCopyApplicationURLsForBundleIdentifier() failed while trying to determine \
                    the application with bundle identifier dev.getservo.mac.\n";
        assert!(format!("{:?}", failure(said)).contains("is not on this Mac"));
        let other = format!("{:?}", failure("No such file\n"));
        assert!(other.contains("did not open the Servo app: No such file"));
    }

    #[test]
    fn on_linux_the_app_beside_this_servo_comes_first() {
        let at = tempfile::tempdir().unwrap();
        let (own, other) = (at.path().join("own"), at.path().join("other"));
        for folder in [&own, &other] {
            std::fs::create_dir(folder).unwrap();
        }
        let path = std::env::join_paths([Path::new("."), &other]).unwrap();
        let found = || installed(Some(&own.join("servo")), &path);
        assert_eq!(found(), None);
        std::fs::write(other.join(ON_LINUX), "").unwrap();
        assert_eq!(found(), Some(other.join(ON_LINUX)));
        std::fs::write(own.join(ON_LINUX), "").unwrap();
        assert_eq!(found(), Some(own.join(ON_LINUX)));
    }
}
