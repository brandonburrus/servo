//! The window around the page. It runs `servo rpc`, keeps two small files, and shows the menus. What
//! the page may ask of it is all in `commands`.

mod browser;
mod commands;
mod look;
mod menu;
mod servo;
mod shell_env;

use tauri::{Manager, RunEvent, WindowEvent};

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_liquid_glass::init())
        .manage(servo::Servo::default())
        .invoke_handler(tauri::generate_handler![
            commands::start,
            commands::send,
            commands::close,
            commands::end,
            commands::read,
            commands::write,
            commands::choose_folder,
            commands::open_link,
            commands::reveal,
            commands::look,
            commands::quit,
            browser::browser_open,
            browser::browser_place,
            browser::browser_step,
        ])
        .setup(|app| {
            let look = look::Look::load(app.handle());
            menu::set(app.handle(), &look)?;
            let window = look::window(app.handle())?;
            look.show(&window)?;
            app.manage(std::sync::Mutex::new(look));
            Ok(())
        })
        .on_window_event(|window, event| {
            // Sessions go on without a window, and the Dock brings it back.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("the app starts")
        .run(|app, event| match event {
            RunEvent::Reopen { .. } => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            RunEvent::Exit => servo_agent_tauri_browser::end(),
            _ => {}
        });
}
