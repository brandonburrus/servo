//! What the page can ask for. Nothing else of Tauri is open to it but events and moving the window.

use crate::{
    look::{self, Look},
    servo::{Said, Servo},
};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSFontManager, NSFontTraitMask, NSPasteboard};
use serde::Serialize;
use serde_json::{Map, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::Command,
    sync::{Mutex, mpsc},
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, ipc::Channel};
use tauri_plugin_dialog::DialogExt;

type Answer<T> = Result<T, String>;

/// Start `servo rpc`. It says whether the login shell gave its environment.
#[tauri::command]
pub async fn start(app: AppHandle, window: WebviewWindow, heard: Channel<Said>) -> Answer<bool> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Servo>().start(window.label(), heard))
        .await
        .map_err(|error| error.to_string())?
}

/// Blocking the main thread on a full pipe would freeze the window, so this one is async.
#[tauri::command]
pub async fn send(window: WebviewWindow, servo: State<'_, Servo>, line: String) -> Answer<()> {
    servo
        .send(window.label(), &line)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn close(app: AppHandle, window: WebviewWindow) -> Answer<()> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Servo>().close(window.label()))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn end(window: WebviewWindow, servo: State<'_, Servo>) -> Answer<()> {
    servo.end(window.label());
    Ok(())
}

/// The files of the page, by name, so that it can reach no others.
fn file(app: &AppHandle, name: &str) -> Answer<PathBuf> {
    if !["drafts", "edits", "tabs", "workspaces"].contains(&name) {
        return Err(format!("There is no file {name}"));
    }
    let folder = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    Ok(folder.join(format!("{name}.json")))
}

#[tauri::command]
pub async fn read(app: AppHandle, name: String) -> Answer<Option<String>> {
    Ok(fs::read_to_string(file(&app, &name)?).ok())
}

#[tauri::command]
pub async fn write(app: AppHandle, name: String, text: String) -> Answer<()> {
    keep(&file(&app, &name)?, &text).map_err(|error| error.to_string())
}

/// Replace a file at once, readable only by the owner.
pub fn keep(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&new)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    fs::rename(new, path)
}

#[tauri::command]
pub async fn choose_folder(app: AppHandle) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let chosen = app
            .dialog()
            .file()
            .set_can_create_directories(true)
            .blocking_pick_folder()?;
        Some(chosen.into_path().ok()?.to_string_lossy().into_owned())
    })
    .await
    .ok()
    .flatten()
}

/// Where the owner wants to save a file that is called `name` at first. The panel of macOS has asked them
/// before it lets them take the place of another file, and Servo writes only where there is none.
#[tauri::command]
pub async fn choose_save(app: AppHandle, name: String) -> Answer<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let panel = app.dialog().file().set_can_create_directories(true);
        let Some(chosen) = panel.set_file_name(name).blocking_save_file() else {
            return Ok(None);
        };
        let path = chosen.into_path().map_err(|error| error.to_string())?;
        make_room(&path).map_err(|error| error.to_string())?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Take away the file that the owner chose to replace. A folder stays, and Servo refuses it.
fn make_room(path: &std::path::Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(it) if !it.is_dir() => fs::remove_file(path),
        _ => Ok(()),
    }
}

/// The files that the owner chooses for a message.
#[tauri::command]
pub async fn choose_files(app: AppHandle) -> Vec<String> {
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        let chosen = app.dialog().file().blocking_pick_files();
        chosen.unwrap_or_default().into_iter()
    });
    let chosen = chosen.await.into_iter().flatten();
    let paths = chosen.filter_map(|it| it.into_path().ok());
    paths.map(|it| it.to_string_lossy().into_owned()).collect()
}

/// The files that the owner copied, such as in the Finder. Servo reads them, not the page.
#[tauri::command]
pub async fn copied_files() -> Vec<String> {
    let items = NSPasteboard::generalPasteboard().pasteboardItems();
    let items = items.iter().flat_map(|items| items.iter());
    let urls = items.filter_map(|item| {
        let kind = item
            .types()
            .iter()
            .find(|kind| kind.to_string() == "public.file-url")?;
        Some(item.stringForType(&kind)?.to_string())
    });
    urls.filter_map(|url| path_of(&url)).collect()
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

/// Open a link in the browser. The page checks it too, but what it shows is not trusted.
#[tauri::command]
pub async fn open_link(url: String) -> Answer<()> {
    let known = ["https://", "http://", "mailto:"];
    if !known.iter().any(|it| url.to_lowercase().starts_with(it)) {
        return Err("This link does not lead to a page".into());
    }
    open(&[&url])
}

#[tauri::command]
pub async fn reveal(path: String) -> Answer<()> {
    if !path.starts_with('/') {
        return Err("This is not a whole path".into());
    }
    open(&["-R", &path])
}

/// Open a file in the owner's editor for text. Plain `open` would run some files.
#[tauri::command]
pub async fn edit(path: String) -> Answer<()> {
    if !path.starts_with('/') || !std::path::Path::new(&path).is_file() {
        return Err("There is no such file".into());
    }
    open(&["-t", &path])
}

fn open(arguments: &[&str]) -> Answer<()> {
    Command::new("/usr/bin/open")
        .args(arguments)
        .status()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn look(look: State<'_, Mutex<Look>>) -> Answer<Look> {
    Ok(look.lock().map_err(|error| error.to_string())?.clone())
}

/// Change some of how the app looks and behaves. `null` takes a value back to what it is by itself.
#[tauri::command]
pub async fn prefer(app: AppHandle, change: Map<String, Value>) -> Answer<()> {
    look::change(&app, change)
}

/// The font families of this Mac, for text and for code.
#[tauri::command]
pub async fn fonts(app: AppHandle) -> Answer<Fonts> {
    let (send, families) = mpsc::channel();
    // AppKit only answers there.
    app.run_on_main_thread(move || {
        let _ = send.send(MainThreadMarker::new().map(Fonts::read));
    })
    .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || families.recv().ok().flatten())
        .await
        .ok()
        .flatten()
        .ok_or_else(|| "macOS did not list its fonts".into())
}

#[derive(Serialize)]
pub struct Fonts {
    text: Vec<String>,
    code: Vec<String>,
}

impl Fonts {
    fn read(main: MainThreadMarker) -> Self {
        let fonts = NSFontManager::sharedFontManager(main);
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
        Self { text, code }
    }
}

/// Open the settings on `page`, or bring their window to the front.
#[tauri::command]
pub async fn open_settings(app: AppHandle, page: Option<String>) -> Answer<()> {
    look::settings(&app, page.as_deref()).map_err(|error| error.to_string())
}

/// Tell the main window that Servo's settings are not what they were.
#[tauri::command]
pub async fn settings_changed(app: AppHandle) -> Answer<()> {
    app.emit_to(look::MAIN, "picked", "settings")
        .map_err(|error| error.to_string())
}

/// Put `text` in the message field of the main window, which comes to the front in place of the settings.
#[tauri::command]
pub async fn write_message(app: AppHandle, text: String) -> Answer<()> {
    app.emit_to(look::MAIN, "picked", format!("write {text}"))
        .map_err(|error| error.to_string())?;
    look::front(&app);
    match app.get_webview_window(look::SETTINGS) {
        Some(settings) => settings.close().map_err(|error| error.to_string()),
        None => Ok(()),
    }
}

#[tauri::command]
pub async fn show(app: AppHandle) {
    look::front(&app);
}

/// The page has something to show, and later that it is painted, so its window can be seen.
#[tauri::command]
pub async fn drawn(window: WebviewWindow, is_painted: bool) -> Answer<()> {
    let opens = if is_painted { look::reveal } else { look::open };
    opens(&window).map_err(|error| error.to_string())
}

/// Open the place where macOS keeps whether the app may show notices.
#[tauri::command]
pub async fn notice_settings() -> Answer<()> {
    open(&["x-apple.systempreferences:com.apple.Notifications-Settings.extension"])
}

#[tauri::command]
pub async fn quit(app: AppHandle) {
    // Taking them away needs a moment, which the app would not have after this.
    let _ = tauri::async_runtime::spawn_blocking(crate::notices::clear).await;
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::{make_room, path_of};

    #[test]
    fn only_a_file_makes_room() {
        let folder = std::env::temp_dir().join(format!("servo-room-{}", std::process::id()));
        let file = folder.join("a.md");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&file, "old").unwrap();
        make_room(&file).unwrap();
        make_room(&file).unwrap();
        make_room(&folder).unwrap();
        assert!(!file.exists() && folder.is_dir());
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn a_copied_file_is_named_by_its_path() {
        let path = path_of("file:///Users/sam/a%20shot%20%C3%BC.png");
        assert_eq!(path.as_deref(), Some("/Users/sam/a shot ü.png"));
        assert_eq!(path_of("https://example.com/a.png"), None);
        assert_eq!(path_of("file:///.file/id=0.0"), None);
    }
}
