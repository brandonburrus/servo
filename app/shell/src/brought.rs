//! What the owner brings from another app, through its right-click menu: a folder of the Finder, or text that
//! is selected. The main window's page takes it, and opens the quick window with it.

use crate::{commands::files_on, look};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSPasteboard, NSRunningApplication, NSWorkspace};
use objc2_foundation::NSString;
use serde::Serialize;
use std::sync::{Mutex, PoisonError};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Brought {
    Folder(String),
    Text {
        text: String,
        /// The app that it is from.
        from: Option<String>,
    },
}

/// The last one, since the quick window is for one. It waits here while the page starts.
#[derive(Default)]
pub struct Waits(Mutex<Option<Brought>>);

pub fn set_up(app: &AppHandle) {
    let (one, other) = (app.clone(), app.clone());
    let _ = app.run_on_main_thread(move || {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        servo_agent_app_object::serve(
            main,
            Box::new(move |from| comes(&one, folder_on(from))),
            Box::new(move |from| comes(&other, text_on(from))),
        );
    });
}

fn comes(app: &AppHandle, it: Option<Brought>) {
    if it.is_none() {
        return;
    }
    look::stay_shut();
    *app.state::<Waits>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = it;
    let _ = app.emit_to(look::MAIN, "brought", ());
}

/// Several can be chosen, and a session is in one.
fn folder_on(pasteboard: &NSPasteboard) -> Option<Brought> {
    let mut files = files_on(pasteboard).into_iter();
    files
        .find(|it| std::path::Path::new(it).is_dir())
        .map(Brought::Folder)
}

fn text_on(pasteboard: &NSPasteboard) -> Option<Brought> {
    let kind = NSString::from_str("public.utf8-plain-text");
    let text = pasteboard.stringForType(&kind)?.to_string();
    if text.trim().is_empty() {
        return None;
    }
    // The app stays in front, since the panel comes over it. While Servo starts it can be Servo itself.
    let from = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .filter(|it| *it != NSRunningApplication::currentApplication())
        .and_then(|it| it.localizedName())
        .map(|it| it.to_string());
    Some(Brought::Text { text, from })
}

/// The page takes what waits for it. The other windows have the same page and get nothing.
#[tauri::command]
pub async fn brought(
    window: WebviewWindow,
    waits: State<'_, Waits>,
) -> Result<Option<Brought>, String> {
    Ok(match window.label() {
        look::MAIN => waits
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(),
        _ => None,
    })
}
