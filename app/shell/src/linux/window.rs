//! What only Linux has about the windows. They have no title bar of the desktop: the page draws the buttons, where
//! and as many as the desktop has them.

use crate::{
    commands::keep,
    look::{self, MAIN, SETTINGS},
};
use gtk::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, WebviewWindow, WebviewWindowBuilder, Window, Wry,
};
use webkit2gtk::WebViewExt as _;

/// What the desktops have when they say nothing else.
const USUAL: &str = ":minimize,maximize,close";

/// The buttons at each end of a window, from left to right.
#[derive(Debug, Default, PartialEq, Serialize)]
struct Buttons {
    left: Vec<&'static str>,
    right: Vec<&'static str>,
}

/// GTK's own way to say it, such as `appmenu:minimize,close`.
fn buttons(layout: &str) -> Buttons {
    let of = |side: &str| {
        let known = ["minimize", "maximize", "close"];
        let all = side
            .split(',')
            .filter_map(|it| known.into_iter().find(|one| *one == it.trim()));
        all.collect::<Vec<_>>()
    };
    let (left, right) = layout.split_once(':').unwrap_or((layout, ""));
    Buttons {
        left: of(left),
        right: of(right),
    }
}

pub fn dressed<'a>(
    window: WebviewWindowBuilder<'a, Wry, AppHandle>,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let layout = gtk::Settings::default().and_then(|it| it.gtk_decoration_layout());
    let buttons = buttons(layout.as_deref().unwrap_or(USUAL));
    let buttons = serde_json::to_string(&buttons).unwrap_or_default();
    window
        .decorations(false)
        .initialization_script(format!("window.servoButtons = {buttons};"))
}

/// A window made without the focus takes none before it was drawn, so the first time it is seen its keys would
/// go to the main window.
pub fn settings_made(app: &AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window(SETTINGS) else {
        return Ok(());
    };
    comes_back(&window)?;
    window.set_focusable(true)
}

/// What the owner does with one of those buttons.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Press {
    Minimize,
    Maximize,
    Close,
    /// Fill the screen, or stop that.
    Fill,
    /// The page was told that its window should close, and sees to it.
    Heard,
    /// End the app, which the page of the main window does.
    Quit,
}

#[tauri::command]
pub async fn window_press(window: WebviewWindow, press: Press) -> Result<(), String> {
    let done = match press {
        Press::Minimize => window.minimize(),
        Press::Maximize if window.is_maximized().unwrap_or(false) => window.unmaximize(),
        Press::Maximize => window.maximize(),
        Press::Close => window.close(),
        Press::Fill => {
            let fills = !window.is_fullscreen().unwrap_or(false);
            window
                .set_fullscreen(fills)
                .and_then(|()| window.emit_to(window.label(), "full", fills))
        }
        Press::Heard => {
            HEARD.store(true, Ordering::Relaxed);
            Ok(())
        }
        Press::Quit => {
            look::front(window.app_handle());
            window.emit_to(MAIN, "picked", "quit")
        }
    };
    done.map_err(|error| error.to_string())
}

/// Whether the page answered when its window was to close.
static HEARD: AtomicBool = AtomicBool::new(false);
/// How long it may take for that.
const ANSWERS: Duration = Duration::from_secs(3);

/// The page writes what it keeps and then quits. One that hangs must not hold the window open.
pub fn asks_to_close(window: &Window) {
    HEARD.store(false, Ordering::Relaxed);
    let _ = window.emit_to(MAIN, "picked", "close");
    let app = window.app_handle().clone();
    std::thread::spawn(move || {
        std::thread::sleep(ANSWERS);
        if !HEARD.load(Ordering::Relaxed) {
            keep_size();
            app.exit(0);
        }
    });
}

/// WebKit leaves a window empty when the process of its page is gone, so the page is loaded again.
pub fn comes_back(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|it| {
        it.inner()
            .connect_web_process_terminated(|page, _| page.reload());
    })
}

/// How large the main window was, for the next start. Wayland does not say where it is.
/// It is written once the app ends, since a window that is dragged has many sizes.
static SIZE: Mutex<Option<(PathBuf, Size)>> = Mutex::new(None);

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Size {
    width: f64,
    height: f64,
    is_maximized: bool,
}

fn path(app: &AppHandle) -> Option<PathBuf> {
    Some(app.path().app_data_dir().ok()?.join("window.json"))
}

/// The window has another size. Its page shows whether it fills the desktop, and its size is kept.
pub fn sized(window: &Window) {
    let is_maximized = window.is_maximized().unwrap_or(false);
    let _ = window.emit_to(window.label(), "maximized", is_maximized);
    let app = window.app_handle();
    let (Some(path), Ok(size), Ok(scale)) = (path(app), window.inner_size(), window.scale_factor())
    else {
        return;
    };
    if !window.is_visible().unwrap_or(false) || window.is_fullscreen().unwrap_or(false) {
        return;
    }
    let size = size.to_logical::<f64>(scale);
    // The size that it goes back to stays as it was.
    let mut kept = SIZE.lock().unwrap_or_else(PoisonError::into_inner);
    let old = kept.as_ref().map(|(_, it)| *it).or_else(|| read(&path));
    let size = match old {
        Some(old) if is_maximized => Size {
            is_maximized,
            ..old
        },
        _ => Size {
            width: size.width,
            height: size.height,
            is_maximized,
        },
    };
    *kept = Some((path, size));
}

pub fn keep_size() {
    let kept = SIZE.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((path, size)) = kept
        && let Ok(text) = serde_json::to_string(&size)
    {
        let _ = keep(&path, &text);
    }
}

fn read(path: &PathBuf) -> Option<Size> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Put the main window on the screen for the first time.
pub fn appears(window: &WebviewWindow) -> tauri::Result<()> {
    debug_assert!([MAIN, SETTINGS].contains(&window.label()));
    if let Some(size) = path(window.app_handle()).as_ref().and_then(read) {
        window.set_size(LogicalSize::new(size.width, size.height))?;
        if size.is_maximized {
            window.maximize()?;
        }
    }
    window.show()?;
    window.set_focus()
}

/// The window is seen as soon as it is there.
pub fn reveal(_: &WebviewWindow) -> tauri::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_are_where_the_desktop_has_them() {
        assert_eq!(buttons(USUAL).right, ["minimize", "maximize", "close"]);
        // GNOME without changes, and a desktop that has them on the left.
        assert_eq!(buttons("appmenu:close").right, ["close"]);
        let left = buttons("close,minimize:icon");
        assert_eq!((left.left, left.right), (vec!["close", "minimize"], vec![]));
        assert_eq!(buttons(""), Buttons::default());
    }
}
