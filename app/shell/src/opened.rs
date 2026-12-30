//! The folders that macOS hands the app to open, which is how `servo app` names one. They wait here,
//! since the first one can come before the page can hear of it.

use crate::look::MAIN;
use std::sync::{Mutex, PoisonError};
use tauri::{AppHandle, Emitter, Manager, State, Url, WebviewWindow};

#[derive(Default)]
pub struct Opened(Mutex<Vec<String>>);

impl Opened {
    fn add(&self, folders: Vec<String>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(folders);
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

pub fn hear(app: &AppHandle, urls: &[Url]) {
    let folders = folders(urls);
    if folders.is_empty() {
        return;
    }
    app.state::<Opened>().add(folders);
    let _ = app.emit_to(MAIN, "picked", "opened");
}

/// The page takes what waits for it. The other windows have the same page and get nothing.
#[tauri::command]
pub async fn opened(
    window: WebviewWindow,
    opened: State<'_, Opened>,
) -> Result<Vec<String>, String> {
    Ok(match window.label() {
        MAIN => opened.take(),
        _ => Vec::new(),
    })
}

/// Files are left out, since the app opens none.
fn folders(urls: &[Url]) -> Vec<String> {
    urls.iter()
        .filter_map(|url| url.to_file_path().ok())
        .filter(|path| path.is_dir())
        .filter_map(|path| path.into_os_string().into_string().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_folders_wait_and_each_is_given_once() {
        let folder = std::env::temp_dir().join(format!("servo opened {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.md");
        std::fs::write(&file, "").unwrap();
        let urls = [
            Url::from_file_path(&folder).unwrap(),
            Url::from_file_path(&file).unwrap(),
            Url::parse("https://example.com/").unwrap(),
        ];
        let opened = Opened::default();
        opened.add(folders(&urls));
        assert_eq!(opened.take(), [folder.to_str().unwrap()]);
        assert!(opened.take().is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
