//! Files, links, and fonts, as the desktop has them. GTK and its libraries do it all, which Tauri brings.

use crate::commands::Fonts;
use gtk::{gdk, gio, glib, pango, prelude::*};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};
use tauri::{AppHandle, Url};

type Answer<T> = Result<T, String>;

/// How long another app may take to say which files were copied in it.
const SAYS: Duration = Duration::from_secs(2);
/// How long the file manager may take to start.
const STARTS: i32 = 10_000;

pub async fn copied_files(app: &AppHandle) -> Vec<String> {
    let (send, files) = mpsc::channel();
    // GTK only answers there.
    let _ = app.run_on_main_thread(move || {
        gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).request_uris(move |_, all| {
            let _ = send.send(all.iter().filter_map(|it| path_of(it)).collect());
        });
    });
    tauri::async_runtime::spawn_blocking(move || files.recv_timeout(SAYS).unwrap_or_default())
        .await
        .unwrap_or_default()
}

fn path_of(url: &str) -> Option<String> {
    let path = Url::parse(url).ok()?.to_file_path().ok()?;
    path.into_os_string().into_string().ok()
}

pub fn open_link(url: &str) -> Answer<()> {
    gio::AppInfo::launch_default_for_uri(url, None::<&gio::AppLaunchContext>).map_err(words)
}

/// Show a file in the file manager, which has it chosen. One that can't is given the folder.
pub fn show_file(path: &str) -> Answer<()> {
    let url = url_of(Path::new(path))?;
    let shown =
        gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).and_then(|bus| {
            bus.call_sync(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1",
                "ShowItems",
                Some(&(vec![url], String::new()).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                STARTS,
                None::<&gio::Cancellable>,
            )
        });
    if shown.is_ok() {
        return Ok(());
    }
    let folder = Path::new(path).parent().unwrap_or(Path::new("/"));
    open_link(&url_of(folder)?)
}

/// Open a file in the owner's app for plain text. The app that the file's own kind has could run it.
pub fn edit_file(path: &str) -> Answer<()> {
    let app = gio::AppInfo::default_for_type("text/plain", false)
        .ok_or("This computer has no app for text files")?;
    app.launch(&[gio::File::for_path(path)], None::<&gio::AppLaunchContext>)
        .map_err(words)
}

fn url_of(path: &Path) -> Answer<String> {
    let url = Url::from_file_path(path).map_err(|()| "This is not a whole path")?;
    Ok(url.into())
}

fn words(error: glib::Error) -> String {
    error.message().to_owned()
}

/// On the main thread.
pub fn fonts() -> Option<Fonts> {
    let (mut text, mut code) = (Vec::new(), Vec::new());
    for family in gdk::pango_context_get()?.list_families() {
        let name = pango::prelude::FontFamilyExt::name(&family).to_string();
        if family.is_monospace() {
            code.push(name.clone());
        }
        text.push(name);
    }
    text.sort();
    code.sort();
    Some(Fonts { text, code })
}

/// The `servo` of the package, which is beside the app.
pub fn own_servo(app: &Path) -> Option<PathBuf> {
    Some(app.parent()?.join("servo"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_file_is_named_by_its_path() {
        let path = path_of("file:///home/sam/a%20shot%20%C3%BC.png");
        assert_eq!(path.as_deref(), Some("/home/sam/a shot ü.png"));
        assert_eq!(path_of("https://example.com/a.png"), None);
    }
}
