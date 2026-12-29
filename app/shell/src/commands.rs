//! What the page can ask for. Nothing else of Tauri is open to it but events and moving the window.

use crate::{
    look::Look,
    servo::{Said, Servo},
};
use std::{
    fs, io::Write, os::unix::fs::OpenOptionsExt, path::PathBuf, process::Command, sync::Mutex,
};
use tauri::{AppHandle, Manager, State, ipc::Channel};
use tauri_plugin_dialog::DialogExt;

type Answer<T> = Result<T, String>;

/// Start `servo rpc`. It says whether the login shell gave its environment.
#[tauri::command]
pub async fn start(app: AppHandle, heard: Channel<Said>) -> Answer<bool> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Servo>().start(heard))
        .await
        .map_err(|error| error.to_string())?
}

/// Blocking the main thread on a full pipe would freeze the window, so this one is async.
#[tauri::command]
pub async fn send(servo: State<'_, Servo>, line: String) -> Answer<()> {
    servo.send(&line).map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn close(app: AppHandle) -> Answer<()> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Servo>().close())
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn end(servo: State<'_, Servo>) -> Answer<()> {
    servo.end();
    Ok(())
}

/// The files of the page, by name, so that it can reach no others.
fn file(app: &AppHandle, name: &str) -> Answer<PathBuf> {
    if !["drafts", "workspaces"].contains(&name) {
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

#[tauri::command]
pub async fn quit(app: AppHandle) {
    app.exit(0);
}
