//! What the owner brings from another app, through its right-click menu: a folder of the Finder, or text that
//! is selected. The main window's page takes it, and opens the quick window with it.

use crate::{commands::files_on, look};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSPasteboard, NSRunningApplication,
};
use objc2_foundation::NSString;
use serde::Serialize;
use std::{
    sync::{Mutex, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};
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
            Box::new(move |from| comes(&other, text_on(main, from))),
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
    let app = app.clone();
    thread::spawn(move || {
        gives_back(&app);
        let _ = app.emit_to(look::MAIN, "brought", ());
    });
}

/// macOS brings the app to the front for a service, a moment before or after it calls. The panel comes over the other app,
/// so that one gets its place back first: while the front changes, the panel would lose the keyboard and close.
fn gives_back(app: &AppHandle) {
    let begun = Instant::now();
    let mut was_front = false;
    while begun.elapsed() < if was_front { SETTLES } else { COMES } {
        let (says, hears) = mpsc::channel();
        let _ = app.run_on_main_thread(move || {
            let _ = says.send(MainThreadMarker::new().is_some_and(yields));
        });
        match hears.recv() {
            Ok(true) => was_front = true,
            Ok(false) if was_front => return,
            _ => {}
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// How long macOS may take to bring this app to the front, and the other one back.
const COMES: Duration = Duration::from_millis(300);
const SETTLES: Duration = Duration::from_millis(1500);

/// Let the other app to the front, if this one just took its place.
fn yields(main: MainThreadMarker) -> bool {
    let own = NSApplication::sharedApplication(main);
    let other = servo_agent_app_object::other(main).filter(|_| own.isActive());
    if let Some(other) = &other {
        own.yieldActivationToApplication(other);
        other.activateFromApplication_options(
            &NSRunningApplication::currentApplication(),
            NSApplicationActivationOptions::empty(),
        );
    }
    other.is_some()
}

/// Several can be chosen, and a session is in one.
fn folder_on(pasteboard: &NSPasteboard) -> Option<Brought> {
    eprintln!("TRY types {:?}", pasteboard.types());
    for it in pasteboard.pasteboardItems().iter().flat_map(|it| it.iter()) {
        for kind in &it.types() {
            eprintln!("TRY item {kind}: {:?}", it.stringForType(&kind));
        }
    }
    eprintln!("TRY files {:?}", files_on(pasteboard));
    let mut files = files_on(pasteboard).into_iter();
    files
        .find(|it| std::path::Path::new(it).is_dir())
        .map(Brought::Folder)
}

fn text_on(main: MainThreadMarker, pasteboard: &NSPasteboard) -> Option<Brought> {
    let kind = NSString::from_str("public.utf8-plain-text");
    let text = pasteboard.stringForType(&kind)?.to_string();
    if text.trim().is_empty() {
        return None;
    }
    let from = servo_agent_app_object::other(main)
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
