//! Files and fonts, as macOS has them.

use super::window;
use crate::commands::Fonts;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSFontManager, NSFontTraitMask, NSPasteboard};
use objc2_foundation::{NSArray, NSString};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tauri::{AppHandle, WebviewWindow};

type Answer<T> = Result<T, String>;

pub async fn copied_files(_: &AppHandle) -> Vec<String> {
    files_on(&NSPasteboard::generalPasteboard())
}

pub fn files_on(pasteboard: &NSPasteboard) -> Vec<String> {
    let items = pasteboard.pasteboardItems();
    let items = items.iter().flat_map(|items| items.iter());
    let urls = items.filter_map(|item| {
        let kind = item
            .types()
            .iter()
            .find(|kind| kind.to_string() == "public.file-url")?;
        Some(item.stringForType(&kind)?.to_string())
    });
    let paths: Vec<String> = urls.filter_map(|url| path_of(&url)).collect();
    if paths.is_empty() {
        return named_on(pasteboard);
    }
    paths
}

/// The paths as the Finder gives them to a service, in the older way: one list for all.
fn named_on(pasteboard: &NSPasteboard) -> Vec<String> {
    let all = pasteboard.propertyListForType(&NSString::from_str("NSFilenamesPboardType"));
    let all = all.and_then(|it| it.downcast::<NSArray>().ok());
    let names = all.iter().flat_map(|it| it.iter());
    names
        .filter_map(|it| Some(it.downcast::<NSString>().ok()?.to_string()))
        .collect()
}

/// The path in the address of a file. The Finder names files by a number, which leads to the same file.
fn path_of(url: &str) -> Option<String> {
    let path = tauri::Url::parse(url).ok()?.to_file_path().ok()?;
    let path = match path.starts_with("/.file") {
        true => fs::canonicalize(path).ok()?,
        false => path,
    };
    path.into_os_string().into_string().ok()
}

/// The owner began to drag the file at `path`, which other apps then get.
#[tauri::command]
pub async fn drag(window: WebviewWindow, path: String) -> Answer<()> {
    // A link can lead out of the project, and a command of Servo's could have made it.
    let is_file = fs::symlink_metadata(&path).is_ok_and(|it| it.is_file());
    if !Path::new(&path).is_absolute() || !is_file {
        return Err("There is no such file".into());
    }
    let label = window.label().to_owned();
    window
        .run_on_main_thread(move || {
            if let (Some(main), Some(window)) = (MainThreadMarker::new(), window::native(&label)) {
                servo_agent_app_object::drag(main, &window, &path);
            }
        })
        .map_err(|error| error.to_string())
}

pub fn open_link(url: &str) -> Answer<()> {
    open(&[url])
}

pub fn show_file(path: &str) -> Answer<()> {
    open(&["-R", path])
}

pub fn edit_file(path: &str) -> Answer<()> {
    open(&["-t", path])
}

/// Open the place where macOS keeps whether the app may show notices.
#[tauri::command]
pub async fn notice_settings() -> Answer<()> {
    open(&["x-apple.systempreferences:com.apple.Notifications-Settings.extension"])
}

/// Open the place where macOS keeps which apps may use the microphone.
#[tauri::command]
pub async fn microphone_settings() -> Answer<()> {
    open(&["x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"])
}

fn open(arguments: &[&str]) -> Answer<()> {
    Command::new("/usr/bin/open")
        .args(arguments)
        .status()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// The `servo` in the app, which is beside the folder of its program.
pub fn own_servo(app: &Path) -> Option<PathBuf> {
    Some(app.parent()?.parent()?.join("Helpers/servo"))
}

/// On the main thread.
pub fn fonts() -> Option<Fonts> {
    let fonts = NSFontManager::sharedFontManager(MainThreadMarker::new()?);
    let (mut text, mut code) = (Vec::new(), Vec::new());
    // One whose name begins with a dot is the system's own.
    for family in fonts
        .availableFontFamilies()
        .iter()
        .filter(|it| !it.to_string().starts_with('.'))
    {
        let is_fixed = fonts
            .fontWithFamily_traits_weight_size(&family, NSFontTraitMask::empty(), 5, 12.0)
            .is_some_and(|it| it.isFixedPitch());
        if is_fixed {
            code.push(family.to_string());
        }
        text.push(family.to_string());
    }
    Some(Fonts { text, code })
}

#[cfg(test)]
mod tests {
    use super::path_of;

    #[test]
    fn a_copied_file_is_named_by_its_path() {
        let path = path_of("file:///Users/sam/a%20shot%20%C3%BC.png");
        assert_eq!(path.as_deref(), Some("/Users/sam/a shot ü.png"));
        assert_eq!(path_of("https://example.com/a.png"), None);
        assert_eq!(path_of("file:///.file/id=0.0"), None);
    }
}
