//! The menus of the app. Most items only tell the page their name, which does the work.

use super::quick::{self, QUICK};
use crate::look::{self, Look, MAIN, SETTINGS};
use serde_json::Map;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tauri::{
    AppHandle, Emitter, Manager, Wry,
    menu::{CheckMenuItem, MenuBuilder, MenuItem, SubmenuBuilder},
};

const DOCS: &str = "https://getservo.dev/docs/";

const LIGHTS: [(&str, &str); 3] = [
    ("lights-none", "None"),
    ("lights-monotone", "Monotone"),
    ("lights-rainbow", "Rainbow"),
];

/// What the owner can give another shortcut, with the one it has by itself. `page/src/model/keys.ts` has
/// the same.
const ACTIONS: [(&str, &str, Option<&str>); 39] = [
    ("new", "New Session", Some("Cmd+KeyN")),
    ("project", "New Project…", Some("Shift+Cmd+KeyN")),
    ("folder", "Open Folder…", Some("Cmd+KeyO")),
    ("search", "Search…", Some("Cmd+KeyK")),
    ("sessions", "All Sessions", Some("Shift+Cmd+KeyA")),
    ("back", "Back", Some("Cmd+BracketLeft")),
    ("forward", "Forward", Some("Cmd+BracketRight")),
    ("next-session", "Next Session", Some("Alt+Cmd+ArrowDown")),
    (
        "previous-session",
        "Previous Session",
        Some("Alt+Cmd+ArrowUp"),
    ),
    ("rename", "Rename", None),
    ("archive", "Archive", None),
    ("export", "Export…", None),
    ("delete", "Delete…", None),
    ("stop", "Stop", Some("Cmd+Period")),
    ("card", "Go to the Question", Some("Cmd+KeyJ")),
    ("end", "Go to the End", Some("Ctrl+Cmd+ArrowDown")),
    ("find", "Find…", Some("Cmd+KeyF")),
    ("find-next", "Find Next", Some("Cmd+KeyG")),
    ("find-previous", "Find Previous", Some("Shift+Cmd+KeyG")),
    ("model", "Choose the Model…", None),
    ("effort", "Choose the Effort…", None),
    ("run-script", "Run or Stop a Script", Some("Cmd+KeyR")),
    ("open-in", "Open in Another App", Some("Shift+Cmd+KeyO")),
    ("sidebar", "Show or Hide the Sidebar", Some("Ctrl+Cmd+KeyS")),
    ("panel", "Show or Hide the Side Panel", Some("Alt+Cmd+KeyB")),
    ("next-tab", "Show Next Tab", Some("Ctrl+Tab")),
    ("previous-tab", "Show Previous Tab", Some("Ctrl+Shift+Tab")),
    ("changes", "Changes", Some("Cmd+Digit1")),
    ("files", "Files", Some("Cmd+Digit2")),
    ("terminal", "Terminal", Some("Ctrl+Backquote")),
    ("pulls", "Pull Requests", Some("Cmd+Digit5")),
    ("branches", "Branches…", None),
    ("inspector", "Inspector", Some("Alt+Cmd+KeyI")),
    ("annotate", "Annotate the Page", Some("Shift+Cmd+KeyM")),
    ("automations", "Automations", None),
    ("workflows", "Workflows", None),
    ("reflection", "Reflection", None),
    ("memory", "Memory", None),
    ("usage", "Usage", None),
];

/// The items that say what is chosen.
pub struct Marks {
    lights: Mutex<Vec<CheckMenuItem<Wry>>>,
}

impl Marks {
    fn lights(&self) -> MutexGuard<'_, Vec<CheckMenuItem<Wry>>> {
        self.lights.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set(&self, look: &Look) {
        // Without the lock, since an item waits for the main thread, which may be here too.
        let lights = self.lights().clone();
        for it in &lights {
            let _ = it.set_checked(it.id().as_ref().strip_prefix("lights-") == Some(&look.lights));
        }
    }
}

/// The shortcut of the action `id`, where `None` from the owner is none.
fn key_of<'a>(id: &str, usual: Option<&'a str>, look: &'a Look) -> Option<&'a str> {
    match look.page.get("keys").and_then(|keys| keys.get(id)) {
        Some(own) => own.as_str(),
        None => usual,
    }
}

pub fn set(app: &AppHandle, look: &Look) -> tauri::Result<()> {
    app.manage(Marks {
        lights: Mutex::default(),
    });
    draw(app, look)?;
    app.on_menu_event(|app, event| picked(app, event.id().as_ref()));
    Ok(())
}

/// The menus again when their shortcuts are others. An item on macOS can't be without one that it had.
pub fn follow(app: &AppHandle, old: &Look, new: &Look) {
    if old.page.get("keys") != new.page.get("keys")
        && let Err(error) = draw(app, new)
    {
        eprintln!("The menus have no new shortcuts: {error}");
    }
}

/// The app starts with menus in any case, so one that macOS can't have leaves all as they are by themselves.
fn draw(app: &AppHandle, look: &Look) -> tauri::Result<()> {
    build(app, look).or_else(|_| {
        let mut usual = look.clone();
        usual.page.remove("keys");
        build(app, &usual)
    })
}

fn build(app: &AppHandle, look: &Look) -> tauri::Result<()> {
    let item =
        |id: &str, name: &str, key: Option<&str>| MenuItem::with_id(app, id, name, true, key);
    let action = |id: &str| {
        let (_, name, usual) = ACTIONS
            .iter()
            .find(|(it, ..)| *it == id)
            .expect("every action of the menus is in `ACTIONS`");
        item(id, name, key_of(id, *usual, look))
    };
    let check = |id: &str, name: &str, is_on: bool| {
        CheckMenuItem::with_id(app, id, name, true, is_on, None::<&str>)
    };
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
        .item(&action("new")?)
        .item(&action("project")?)
        .item(&action("folder")?)
        .separator()
        .item(&action("search")?)
        .separator()
        .item(&item("close-tab", "Close Tab", Some("Cmd+W"))?)
        .item(&item("close-window", "Close Window", Some("Cmd+Shift+W"))?)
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
        .item(&action("find")?)
        .item(&action("find-next")?)
        .item(&action("find-previous")?)
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .item(&action("sidebar")?)
        .item(&action("panel")?)
        .item(&action("changes")?)
        .item(&action("files")?)
        .item(&action("terminal")?)
        .item(&action("inspector")?)
        .item(&action("pulls")?)
        .item(&action("branches")?)
        .item(&action("annotate")?)
        .separator()
        .item(&action("sessions")?)
        .item(&action("automations")?)
        .item(&action("workflows")?)
        .item(&action("reflection")?)
        .item(&action("memory")?)
        .item(&action("usage")?)
        .separator()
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
        .item(&action("back")?)
        .item(&action("forward")?)
        .item(&action("next-session")?)
        .item(&action("previous-session")?)
        .separator()
        .item(&action("card")?)
        .item(&action("end")?)
        .separator()
        .item(&action("model")?)
        .item(&action("effort")?)
        .item(&action("stop")?)
        .separator()
        .item(&action("run-script")?)
        .item(&action("open-in")?)
        .separator()
        .item(&action("rename")?)
        .item(&action("archive")?)
        .item(&action("export")?)
        .item(&action("delete")?)
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .separator()
        .item(&action("next-tab")?)
        .item(&action("previous-tab")?)
        .build()?;
    let help = SubmenuBuilder::new(app, "Help")
        .item(&item("help-docs", "Servo Documentation", None)?)
        .item(&item("help-keys", "Keyboard Shortcuts", None)?)
        .build()?;
    app.set_menu(
        MenuBuilder::new(app)
            .items(&[&servo, &file, &edit, &view, &session, &window, &help])
            .build()?,
    )?;
    // macOS puts its search of the menus there.
    help.set_as_help_menu_for_nsapp()?;

    *app.state::<Marks>().lights() = lights;
    Ok(())
}

fn picked(app: &AppHandle, id: &str) {
    // These are the keys that the owner tries for a shortcut, which can't be the ones that every app has.
    if quick::is_recording() && !["quit", "open-settings"].contains(&id) {
        return;
    }
    if id == "open-settings" {
        let _ = look::settings(app, None);
    } else if id == "help-keys" {
        let _ = look::settings(app, Some("keys".to_owned()));
    } else if id == "help-docs" {
        let _ = super::open_link(DOCS);
    } else if ["close-tab", "close-window"].contains(&id) {
        closes(app, id);
    } else if let Some(kind) = id.strip_prefix("lights-") {
        let change = Map::from_iter([("lights".to_owned(), kind.into())]);
        let _ = look::change(app, change);
    } else {
        tell(app, id);
    }
}

/// Close the window in front. The main one may have a tab to close first, which its page knows. Without a window in
/// front, such as after the last one was closed, nothing closes unseen.
fn closes(app: &AppHandle, id: &str) {
    if quick::is_open() {
        return quick::close(app);
    }
    let windows = app.webview_windows();
    let Some(window) = windows
        .into_values()
        .find(|it| it.is_focused().unwrap_or(false))
    else {
        return;
    };
    if id == "close-tab" && window.label() == MAIN {
        let _ = app.emit_to(MAIN, "picked", id);
    } else {
        let _ = window.close();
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
    let shows = [
        "new",
        "folder",
        "search",
        "sessions",
        "next-session",
        "previous-session",
        "card",
        "quit",
        "automations",
        "workflows",
        "reflection",
        "memory",
        "usage",
    ]
    .contains(&name);
    if in_settings && both {
        let _ = app.emit_to(SETTINGS, "picked", name);
        return;
    }
    // What is for the conversation must not reach it from behind the settings.
    if in_settings && !shows {
        return;
    }
    if shows {
        look::front(app);
    }
    let _ = app.emit_to(MAIN, "picked", name);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_action_has_the_shortcut_that_the_owner_gave_it() {
        let mut look = Look::default();
        look.page.insert(
            "keys".into(),
            json!({ "new": "Ctrl+Cmd+KeyN", "stop": null }),
        );
        let of = |id: &str| {
            let (_, _, usual) = ACTIONS.iter().find(|(it, ..)| *it == id).unwrap();
            key_of(id, *usual, &look)
        };
        assert_eq!(of("new"), Some("Ctrl+Cmd+KeyN"));
        assert_eq!(of("stop"), None);
        assert_eq!(of("find"), Some("Cmd+KeyF"));
        assert_eq!(of("usage"), None);
    }
}
