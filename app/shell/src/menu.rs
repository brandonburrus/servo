//! The menus of the app. Most items only tell the page their name, which does the work.

use crate::{
    look::{self, Look, MAIN, SETTINGS},
    quick::{self, QUICK},
};
use serde_json::{Map, Value};
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, Manager, Wry,
    menu::{CheckMenuItem, MenuBuilder, MenuItem, SubmenuBuilder},
};

const LIGHTS: [(&str, &str); 3] = [
    ("lights-none", "None"),
    ("lights-monotone", "Monotone"),
    ("lights-rainbow", "Rainbow"),
];

/// The items that say what is chosen.
pub struct Marks {
    glass: CheckMenuItem<Wry>,
    lights: Vec<CheckMenuItem<Wry>>,
}

impl Marks {
    pub fn set(&self, look: &Look) {
        let _ = self.glass.set_checked(look.glass);
        for it in &self.lights {
            let _ = it.set_checked(it.id().as_ref().strip_prefix("lights-") == Some(&look.lights));
        }
    }
}

pub fn set(app: &AppHandle, look: &Look) -> tauri::Result<()> {
    let item =
        |id: &str, name: &str, key: Option<&str>| MenuItem::with_id(app, id, name, true, key);
    let check = |id: &str, name: &str, is_on: bool| {
        CheckMenuItem::with_id(app, id, name, true, is_on, None::<&str>)
    };
    let glass = check("glass", "Liquid Glass", look.glass)?;
    let lights = LIGHTS
        .iter()
        .map(|(id, name)| check(id, name, id.ends_with(&look.lights)))
        .collect::<tauri::Result<Vec<_>>>()?;
    let mut lit = SubmenuBuilder::new(app, "Message Field Lights");
    for it in &lights {
        lit = lit.item(it);
    }
    let servo = SubmenuBuilder::new(app, "Servo")
        .about(None)
        .separator()
        .item(&item("open-settings", "Settings…", Some("Cmd+,"))?)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&item("quit", "Quit Servo", Some("Cmd+Q"))?)
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(&item("new", "New Session", Some("Cmd+N"))?)
        .item(&item("project", "New Project…", Some("Cmd+Shift+N"))?)
        .item(&item("folder", "Open Folder…", Some("Cmd+O"))?)
        .separator()
        .item(&item("search", "Search…", Some("Cmd+K"))?)
        .separator()
        .close_window()
        .build()?;
    // The field draws its text anew, so what WebKit could undo is not what was typed.
    let edit = SubmenuBuilder::new(app, "Edit")
        .item(&item("undo", "Undo", Some("Cmd+Z"))?)
        .item(&item("redo", "Redo", Some("Cmd+Shift+Z"))?)
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .separator()
        .item(&item("find", "Find…", Some("Cmd+F"))?)
        .item(&item("find-next", "Find Next", Some("Cmd+G"))?)
        .item(&item(
            "find-previous",
            "Find Previous",
            Some("Cmd+Shift+G"),
        )?)
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .item(&item(
            "sidebar",
            "Show or Hide the Sidebar",
            Some("Ctrl+Cmd+S"),
        )?)
        .item(&item(
            "panel",
            "Show or Hide the Side Panel",
            Some("Alt+Cmd+B"),
        )?)
        .item(&item("changes", "Changes", Some("Cmd+1"))?)
        .item(&item("files", "Files", Some("Cmd+2"))?)
        .item(&item("terminal", "Terminal", Some("Ctrl+Backquote"))?)
        .item(&item("inspector", "Inspector", Some("Alt+Cmd+I"))?)
        .item(&item("pulls", "Pull Requests", Some("Cmd+5"))?)
        .item(&item("annotate", "Annotate the Page", Some("Cmd+Shift+M"))?)
        .item(&item("sessions", "All Sessions", Some("Cmd+Shift+A"))?)
        .separator()
        .item(&glass)
        .item(&lit.build()?)
        .separator()
        .item(&item("zoom-none", "Actual Size", Some("Cmd+0"))?)
        // This is the sign itself, on whichever key a keyboard has it. The page hears `Cmd+=`.
        .item(&item("zoom-in", "Zoom In", Some("Cmd+NumpadAdd"))?)
        .item(&item("zoom-out", "Zoom Out", Some("Cmd+-"))?)
        .separator()
        .fullscreen()
        .build()?;
    let session = SubmenuBuilder::new(app, "Session")
        .item(&item("back", "Back", Some("Cmd+["))?)
        .item(&item("forward", "Forward", Some("Cmd+]"))?)
        .separator()
        .item(&item("card", "Go to the Question", Some("Cmd+J"))?)
        .item(&item("end", "Go to the End", Some("Alt+Cmd+Down"))?)
        .separator()
        .item(&item("stop", "Stop", Some("Cmd+."))?)
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .build()?;
    app.set_menu(
        MenuBuilder::new(app)
            .items(&[&servo, &file, &edit, &view, &session, &window])
            .build()?,
    )?;

    app.manage(Marks { glass, lights });
    app.on_menu_event(|app, event| picked(app, event.id().as_ref()));
    Ok(())
}

fn picked(app: &AppHandle, id: &str) {
    // These are the keys that the owner tries for a shortcut, which can't be the ones that every app has.
    if quick::is_recording() && !["quit", "open-settings"].contains(&id) {
        return;
    }
    let choose = |name: &str, value: Value| {
        let _ = look::change(app, Map::from_iter([(name.to_owned(), value)]));
    };
    if id == "open-settings" {
        let _ = look::settings(app, None);
    } else if id == "glass" {
        let is_on = app.state::<Mutex<Look>>().lock().is_ok_and(|it| it.glass);
        choose("glass", Value::Bool(!is_on));
    } else if let Some(kind) = id.strip_prefix("lights-") {
        choose("lights", kind.into());
    } else {
        tell(app, id);
    }
}

/// Tell the page in front what was picked.
fn tell(app: &AppHandle, name: &str) {
    if quick::is_open() && ["undo", "redo"].contains(&name) {
        let _ = app.emit_to(QUICK, "picked", name);
        return;
    }
    let in_settings = app
        .get_webview_window(SETTINGS)
        .is_some_and(|it| it.is_focused().unwrap_or(false));
    let both = ["undo", "redo"].contains(&name) || name.starts_with("zoom-");
    // A hidden window still hears it, and the ones that show something need it.
    let shows = ["new", "folder", "search", "sessions", "card", "quit"].contains(&name);
    if in_settings && both {
        let _ = app.emit_to(SETTINGS, "picked", name);
        return;
    }
    // What is for the conversation must not reach it from behind the settings.
    if in_settings && !shows {
        return;
    }
    if shows && let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.show();
        let _ = window.set_focus();
    }
    let _ = app.emit_to(MAIN, "picked", name);
}
