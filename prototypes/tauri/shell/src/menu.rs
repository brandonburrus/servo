//! The menus of the app. Most items only tell the page their name, which does the work.

use crate::look::Look;
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, Manager, Wry,
    menu::{CheckMenuItem, MenuBuilder, MenuItem, SubmenuBuilder},
};

/// How much of what is behind the window is seen through the glass.
const BLURS: [(&str, &str); 3] = [
    ("blur-light", "Light"),
    ("blur-medium", "Medium"),
    ("blur-strong", "Strong"),
];
const LIGHTS: [(&str, &str); 3] = [
    ("lights-none", "None"),
    ("lights-monotone", "Monotone"),
    ("lights-rainbow", "Rainbow"),
];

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
    let blurs = BLURS
        .iter()
        .map(|(id, name)| check(id, name, id.ends_with(&look.blur)))
        .collect::<tauri::Result<Vec<_>>>()?;
    let mut blurred = SubmenuBuilder::new(app, "Background Blur");
    for it in &blurs {
        blurred = blurred.item(it);
    }
    let mut lit = SubmenuBuilder::new(app, "Message Field Lights");
    for it in &lights {
        lit = lit.item(it);
    }
    let servo = SubmenuBuilder::new(app, "Servo Tauri")
        .about(None)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&item("quit", "Quit Servo Tauri", Some("Cmd+Q"))?)
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(&item("new", "New Session", Some("Cmd+N"))?)
        .item(&item("folder", "Open Folder…", Some("Cmd+O"))?)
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
        .item(&item("terminal", "Show or Hide Terminal Sessions", None)?)
        .separator()
        .item(&glass)
        .item(&blurred.build()?)
        .item(&lit.build()?)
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

    app.on_menu_event(move |app, event| {
        picked(app, event.id().as_ref(), &glass, &blurs, &lights);
    });
    Ok(())
}

fn picked(
    app: &AppHandle,
    id: &str,
    glass: &CheckMenuItem<Wry>,
    blurs: &[CheckMenuItem<Wry>],
    lights: &[CheckMenuItem<Wry>],
) {
    let state = app.state::<Mutex<Look>>();
    let Ok(mut look) = state.lock() else { return };
    let mut name = id;
    if id == "glass" {
        look.glass = !look.glass;
        name = if look.glass { "glass-on" } else { "glass-off" };
        let _ = glass.set_checked(look.glass);
        if let Some(window) = app.get_webview_window("main") {
            let _ = look.show(&window);
        }
        look.save(app);
    } else if let Some(kind) = id.strip_prefix("blur-") {
        look.blur = kind.into();
        for it in blurs {
            let _ = it.set_checked(it.id().as_ref() == id);
        }
        if let Some(window) = app.get_webview_window("main") {
            let _ = look.show(&window);
        }
        look.save(app);
    } else if let Some(kind) = id.strip_prefix("lights-") {
        look.lights = kind.into();
        for it in lights {
            let _ = it.set_checked(it.id().as_ref() == id);
        }
        look.save(app);
    }
    // A hidden window still hears it, and the ones that show something need it.
    if let Some(window) = app.get_webview_window("main")
        && ["new", "folder", "card", "quit"].contains(&id)
    {
        let _ = window.show();
    }
    let _ = app.emit_to("main", "picked", name);
}
