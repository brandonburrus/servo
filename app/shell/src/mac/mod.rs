//! All of the shell that macOS alone has or wants in its own way. `main.rs` names it `system`, and the Linux app has
//! a module with the same functions.

pub mod brought;
pub mod browser;
pub mod files;
mod keys;
mod menu;
pub mod notices;
pub mod quick;
mod window;

pub use files::{copied_files, edit_file, fonts, open_link, own_servo, show_file};
pub use window::{appears, dressed, reveal, settings_made};

use crate::look::{self, Look};
use tauri::{AppHandle, Builder, Manager, Window, WindowEvent, Wry};
use tauri_plugin_global_shortcut::ShortcutState;

/// Before anything else of the app.
pub fn begin(app: Builder<Wry>) -> Builder<Wry> {
    // Before this app comes to the front itself.
    if let Some(main) = objc2::MainThreadMarker::new() {
        servo_agent_app_object::begins(main);
    }
    browser::set_up();
    app.manage(brought::Waits::default()).plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(|app, _, event| {
                if event.state() == ShortcutState::Pressed {
                    quick::pressed(app);
                }
            })
            .build(),
    )
}

pub fn before_window(app: &AppHandle, look: &Look) -> tauri::Result<()> {
    std::thread::spawn(notices::clear);
    menu::set(app, look)
}

pub fn after_window(app: &AppHandle, look: &Look) -> tauri::Result<()> {
    window::corners(app)?;
    // The app is whole without it.
    if let Err(error) = quick::set_up(app, look) {
        eprintln!("There is no item in the menu bar: {error}");
    }
    brought::set_up(app);
    browser::warms();
    Ok(())
}

/// The owner changed how the app looks.
pub fn follow(app: &AppHandle, old: &Look, look: &Look) {
    menu::follow(app, old, look);
    app.state::<menu::Marks>().set(look);
    quick::follow(app, look);
}

/// The page of a window starts again.
pub fn starts_again(window: &str) {
    quick::records(window, false);
}

pub fn hears(window: &Window, event: &WindowEvent) {
    match event {
        // Sessions go on without a window, and the Dock brings it back.
        WindowEvent::CloseRequested { api, .. } if window.label() == look::MAIN => {
            api.prevent_close();
            let _ = window.hide();
        }
        // Full screen begins and ends with one.
        WindowEvent::Resized(_) => {
            let _ = window::corners(window.app_handle());
            if window.label() == look::MAIN {
                let _ = window::remember(window.app_handle());
            }
        }
        WindowEvent::Moved(_) if window.label() == look::MAIN => {
            let _ = window::remember(window.app_handle());
        }
        // The keys of a shortcut are pressed in the window that asks for them.
        WindowEvent::Focused(false) | WindowEvent::Destroyed => {
            quick::records(window.label(), false)
        }
        _ => {}
    }
}

/// The app is about to end.
pub fn leaves() {
    notices::clear();
}

pub fn end() {
    browser::stop();
}
