//! The files that pages give. Each waits until the page of the app says whether it may come, and is written
//! below `~/.servo/browser`, which no command of a session can reach.

use super::{Told, Writing, chromium};
use cef::{
    BeforeDownloadCallback, Browser, CefString, DownloadHandler, DownloadItem,
    DownloadItemCallback, ImplBeforeDownloadCallback, ImplDownloadHandler, ImplDownloadItem,
    ImplDownloadItemCallback, WrapDownloadHandler, rc::Rc, wrap_download_handler,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    os::{raw::c_int, unix::fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

/// One file. A number of Chromium's is only its own within a profile, so the tab goes with it.
#[derive(Default)]
struct File {
    name: String,
    /// Lets it be written, once.
    waits: Option<BeforeDownloadCallback>,
    stops: Option<DownloadItemCallback>,
    is_refused: bool,
}

thread_local! {
    static FOLDER: RefCell<PathBuf> = RefCell::default();
    static FILES: RefCell<HashMap<(String, u32), File>> = RefCell::default();
}

/// Begin with nothing of what an earlier app left behind. `data` is Chromium's own folder.
pub fn start(data: &Path) -> Result<(), String> {
    let folder = data.with_file_name("downloads");
    let _ = fs::remove_dir_all(&folder);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|error| error.to_string())?;
    FOLDER.set(folder);
    Ok(())
}

pub fn stop() {
    FILES.take();
}

/// Have the file `id` of `tab`, or stop it.
pub fn take(tab: &str, id: u32, is_taken: bool) {
    let key = (tab.to_owned(), id);
    // What Chromium does then comes back here, so nothing is borrowed meanwhile.
    let (waits, stops, name) = FILES.with_borrow_mut(|all| {
        let Some(file) = all.get_mut(&key) else {
            return (None, None, String::new());
        };
        file.is_refused |= !is_taken;
        let stops = file.stops.clone().filter(|_| file.is_refused);
        (file.waits.take(), stops, file.name.clone())
    });
    if let Some(stops) = stops {
        return stops.cancel();
    }
    // One that is refused can be stopped only when Chromium tells of it, which it does once it writes.
    if let Some(waits) = waits {
        let path = FOLDER.with_borrow(|folder| folder.join(name));
        waits.cont(Some(&path.to_string_lossy().as_ref().into()), 0);
    }
}

/// Stop what `tab` still writes.
pub fn close(tab: &str) {
    let own: Vec<u32> = FILES.with_borrow(|all| {
        let of_tab = all.keys().filter(|(one, _)| one == tab);
        of_tab.map(|(_, id)| *id).collect()
    });
    for id in own {
        take(tab, id, false);
    }
}

pub fn handler(tab: String) -> DownloadHandler {
    Downloads::new(tab)
}

fn new_name(id: u32) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    format!("d{id}-{}", now.unwrap_or_default().as_nanos())
}

/// Mark it as downloaded, as every browser does, so that macOS checks a program in it before it runs.
fn mark(path: &Path) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let value = format!("0081;{:x};Servo;", now.unwrap_or_default().as_secs());
    Command::new("/usr/bin/xattr")
        .args(["-w", "com.apple.quarantine", &value])
        .arg(path)
        .status()
        .is_ok_and(|it| it.success())
}

wrap_download_handler! {
    struct Downloads { tab: String }
    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _address: Option<&CefString>,
            _method: Option<&CefString>,
        ) -> c_int {
            1
        }
        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            item: Option<&mut DownloadItem>,
            name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> c_int {
            let (Some(item), Some(callback)) = (item, callback) else { return 0 };
            let id = item.id();
            FILES.with_borrow_mut(|all| {
                let file = all.entry((self.tab.clone(), id)).or_default();
                file.name = new_name(id);
                file.waits = Some(callback.clone());
            });
            chromium::tell(Told::Gives {
                tab: self.tab.clone(),
                id,
                name: name.map(ToString::to_string).unwrap_or_default(),
                address: CefString::from(&item.url()).to_string(),
                size: Some(item.total_bytes()).filter(|size| *size > 0),
            });
            1
        }
        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            item: Option<&mut DownloadItem>,
            callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = item else { return };
            let id = item.id();
            let key = (self.tab.clone(), id);
            let is_over = item.is_complete() == 1 || item.is_canceled() == 1 || item.is_interrupted() == 1;
            let (name, is_refused, is_waiting) = FILES.with_borrow_mut(|all| {
                if is_over {
                    let file = all.remove(&key).unwrap_or_default();
                    return (file.name, file.is_refused, false);
                }
                let file = all.entry(key).or_default();
                file.stops = callback.as_ref().map(|it| (**it).clone());
                (file.name.clone(), file.is_refused, file.name.is_empty() || file.waits.is_some())
            });
            if !is_over && is_refused {
                if let Some(callback) = callback {
                    callback.cancel();
                }
                return;
            }
            if is_waiting || name.is_empty() {
                return;
            }
            let path = FOLDER.with_borrow(|folder| folder.join(&name));
            let is_done = item.is_complete() == 1 && !is_refused && mark(&path);
            if is_over && !is_done {
                let _ = fs::remove_file(&path);
            }
            chromium::tell(Told::Writes {
                tab: self.tab.clone(),
                id,
                got: item.received_bytes(),
                size: Some(item.total_bytes()).filter(|size| *size > 0),
                is: match (is_over, is_done) {
                    (false, _) => Writing::Loading,
                    (true, true) => Writing::Done,
                    (true, false) => Writing::Stopped,
                },
                file: name,
            });
        }
    }
}
