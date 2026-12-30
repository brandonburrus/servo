//! The windows around the page. It runs `servo rpc`, keeps a few small files, and shows the menus. What
//! the page may ask of it is all in `commands`.

mod browser;
mod commands;
mod look;
mod menu;
mod notices;
mod servo;
mod shell_env;
mod terminals;

use tauri::{Manager, RunEvent, WindowEvent, webview::PageLoadEvent};

fn main() {
    browser::set_up();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_liquid_glass::init())
        .manage(servo::Servo::default())
        .manage(terminals::Terminals::default())
        // A page that starts again knows nothing of the terminals it had.
        .on_page_load(|page, load| {
            if load.event() == PageLoadEvent::Started {
                page.state::<terminals::Terminals>().end(page.label());
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::start,
            commands::send,
            commands::close,
            commands::end,
            commands::read,
            commands::write,
            commands::choose_folder,
            commands::choose_save,
            commands::choose_files,
            commands::copied_files,
            commands::open_link,
            commands::reveal,
            commands::edit,
            commands::look,
            commands::prefer,
            commands::fonts,
            commands::open_settings,
            commands::settings_changed,
            commands::show,
            commands::drawn,
            commands::notice_settings,
            notices::notifying,
            notices::allow_notices,
            notices::notify,
            notices::withdraw,
            commands::quit,
            browser::browser_start,
            browser::browser_open,
            browser::browser_send,
            browser::browser_place,
            browser::browser_close,
            terminals::terminal_shell,
            terminals::terminal_open,
            terminals::terminal_write,
            terminals::terminal_taken,
            terminals::terminal_resize,
            terminals::terminal_close,
        ])
        .setup(|app| {
            std::thread::spawn(notices::clear);
            let look = look::Look::load(app.handle());
            menu::set(app.handle(), &look)?;
            let window = look::window(app.handle())?;
            look::corners(app.handle())?;
            look.scale(&window);
            look.show(&window)?;
            look.color(app.handle());
            app.manage(std::sync::Mutex::new(look));
            Ok(())
        })
        .on_window_event(|window, event| {
            match event {
                // Sessions go on without a window, and the Dock brings it back.
                WindowEvent::CloseRequested { api, .. } if window.label() == look::MAIN => {
                    api.prevent_close();
                    let _ = window.hide();
                }
                // Full screen begins and ends with one.
                WindowEvent::Resized(_) => {
                    let _ = look::corners(window.app_handle());
                    if window.label() == look::MAIN {
                        let _ = look::remember(window.app_handle());
                    }
                }
                WindowEvent::Moved(_) if window.label() == look::MAIN => {
                    let _ = look::remember(window.app_handle());
                }
                WindowEvent::Destroyed => {
                    let (app, label) = (window.app_handle().clone(), window.label().to_owned());
                    std::thread::spawn(move || app.state::<servo::Servo>().close(&label));
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("the app starts")
        .run(|app, event| match event {
            RunEvent::Reopen { .. } => {
                look::front(app);
            }
            RunEvent::Exit => {
                app.state::<terminals::Terminals>().end_all();
                browser::stop();
            }
            _ => {}
        });
}
