//! The other apps of this Mac that a project can be opened in.

use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSString;
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::{
        LazyLock, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

type Answer<T> = Result<T, String>;

/// What people write code in, and then what they run it in, by their bundle identifiers.
const KNOWN: [&str; 35] = [
    "dev.zed.Zed",
    "dev.zed.Zed-Preview",
    "com.microsoft.VSCode",
    "com.microsoft.VSCodeInsiders",
    "com.vscodium",
    "com.todesktop.230313mzl4w4u92",
    "com.exafunction.windsurf",
    "com.apple.dt.Xcode",
    "com.google.android.studio",
    "com.jetbrains.intellij",
    "com.jetbrains.intellij.ce",
    "com.jetbrains.WebStorm",
    "com.jetbrains.pycharm",
    "com.jetbrains.pycharm.ce",
    "com.jetbrains.goland",
    "com.jetbrains.rustrover",
    "com.jetbrains.CLion",
    "com.jetbrains.PhpStorm",
    "com.jetbrains.rubymine",
    "com.jetbrains.rider",
    "com.sublimetext.4",
    "com.sublimetext.3",
    "com.panic.Nova",
    "com.barebones.bbedit",
    "com.macromates.TextMate",
    "org.vim.MacVim",
    "org.gnu.Emacs",
    "com.mitchellh.ghostty",
    "com.googlecode.iterm2",
    "dev.warp.Warp-Stable",
    "net.kovidgoyal.kitty",
    "com.github.wez.wezterm",
    "org.alacritty",
    "co.zeit.hyper",
    "com.apple.Terminal",
];
/// So many points wide its icon is drawn at most, on a screen with two pixels for each.
const ICON: &str = "64";

/// An app that can open a folder.
#[derive(Debug, serde::Serialize)]
pub struct App {
    path: String,
    name: String,
    /// A PNG picture, or nothing where it has none that can be read.
    icon: Vec<u8>,
}

/// The known ones that are installed, and then those at `added` that are still there.
#[tauri::command]
pub async fn apps(added: Vec<String>) -> Vec<App> {
    let found = tauri::async_runtime::spawn_blocking(move || {
        let mut paths: Vec<PathBuf> = KNOWN.iter().filter_map(|id| installed(id)).collect();
        for path in added.into_iter().map(PathBuf::from) {
            if is_app(&path) && !paths.contains(&path) {
                paths.push(path);
            }
        }
        // Each icon takes two programs a moment, so they are read side by side.
        let read: Vec<_> = paths
            .into_iter()
            .map(|path| thread::spawn(move || app_at(&path)))
            .collect();
        read.into_iter()
            .filter_map(|it| it.join().ok().flatten())
            .collect()
    });
    found.await.unwrap_or_default()
}

/// Open `folder` in the app at `path`, or in the `Finder`.
#[tauri::command]
pub async fn open_in(path: String, folder: String) -> Answer<()> {
    let folder = PathBuf::from(folder);
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(format!("There is no folder {}", folder.display()));
    }
    if path == "Finder" {
        // The Finder would start a folder that is an app.
        let app: &[&str] = if is_app(&folder) {
            &["-R"]
        } else {
            &["-a", "Finder"]
        };
        return opens(app, &folder, "The Finder");
    }
    let app = Path::new(&path);
    let name = name_of(app).unwrap_or_default();
    if !is_app(app) {
        return Err(format!("{name} is not there any more"));
    }
    opens(&["-a", &path], &folder, &name)
}

/// Have the owner choose an app.
#[tauri::command]
pub async fn choose_app(app: AppHandle) -> Option<App> {
    tauri::async_runtime::spawn_blocking(move || {
        let chosen = app
            .dialog()
            .file()
            .set_directory("/Applications")
            .add_filter("Apps", &["app"])
            .blocking_pick_file()?;
        let path = chosen.into_path().ok()?;
        is_app(&path).then(|| app_at(&path))?
    })
    .await
    .ok()
    .flatten()
}

fn opens(app: &[&str], folder: &Path, name: &str) -> Answer<()> {
    let run = Command::new("/usr/bin/open").args(app).arg(folder).output();
    match run {
        Ok(run) if run.status.success() => Ok(()),
        Ok(run) => {
            let said = String::from_utf8_lossy(&run.stderr);
            Err(format!("{name} could not open the folder: {}", said.trim()))
        }
        Err(error) => Err(format!("{name} could not open the folder: {error}")),
    }
}

fn installed(id: &str) -> Option<PathBuf> {
    let workspace = NSWorkspace::sharedWorkspace();
    let url = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(id))?;
    Some(PathBuf::from(url.path()?.to_string())).filter(|it| is_app(it))
}

fn is_app(path: &Path) -> bool {
    path.is_absolute()
        && path.extension().is_some_and(|it| it == "app")
        && path.join("Contents/Info.plist").is_file()
}

fn name_of(path: &Path) -> Option<String> {
    Some(path.file_stem()?.to_str()?.to_owned())
}

fn app_at(path: &Path) -> Option<App> {
    static READ: LazyLock<Mutex<HashMap<PathBuf, Vec<u8>>>> = LazyLock::new(Mutex::default);
    let read = || READ.lock().unwrap_or_else(PoisonError::into_inner);
    let known = read().get(path).cloned();
    let icon = known.unwrap_or_else(|| {
        let icon = icon_of(path).unwrap_or_default();
        read().insert(path.to_owned(), icon.clone());
        icon
    });
    Some(App {
        path: path.to_str()?.to_owned(),
        name: name_of(path)?,
        icon,
    })
}

fn icon_of(app: &Path) -> Option<Vec<u8>> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let said = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIconFile", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()
        .filter(|it| it.status.success())?;
    let name = String::from_utf8(said.stdout).ok()?;
    let mut from = app.join("Contents/Resources").join(name.trim());
    if from.extension().is_none_or(|it| it != "icns") {
        from.as_mut_os_string().push(".icns");
    }
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let to = env::temp_dir().join(format!("servo-icon-{}-{count}.png", process::id()));
    let run = Command::new("/usr/bin/sips")
        .args(["-s", "format", "png", "-z", ICON, ICON])
        .arg(&from)
        .arg("--out")
        .arg(&to)
        .output();
    let png = fs::read(&to).ok();
    let _ = fs::remove_file(&to);
    png.filter(|_| run.is_ok_and(|it| it.status.success()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_of_every_mac_is_found_with_its_icon() {
        let path = installed("com.apple.Terminal").unwrap();
        let app = app_at(&path).unwrap();
        assert_eq!(app.name, "Terminal");
        assert!(app.icon.starts_with(b"\x89PNG"), "{} bytes", app.icon.len());
    }

    #[test]
    fn nothing_opens_without_its_folder_or_its_app() {
        let run = |path: &str, folder: &str| {
            tauri::async_runtime::block_on(open_in(path.into(), folder.into())).unwrap_err()
        };
        assert_eq!(run("Finder", "/no/such"), "There is no folder /no/such");
        assert_eq!(run("/no/Such.app", "/tmp"), "Such is not there any more");
        assert_eq!(run("/bin/sh", "/tmp"), "sh is not there any more");
    }
}
