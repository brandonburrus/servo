//! The windows around the page. It runs `servo rpc`, keeps a few small files, and shows the menus. What
//! the page may ask of it is all in `commands`.

mod brought;
mod browser;
mod canvases;
mod commands;
mod keys;
mod look;
mod menu;
mod notices;
mod opened;
mod quick;
mod servo;
mod shell_env;
mod terminals;

use tauri::{Manager, RunEvent, WindowEvent, webview::PageLoadEvent};
use tauri_plugin_global_shortcut::ShortcutState;

fn main() {
    // Before this app comes to the front itself.
    if let Some(main) = objc2::MainThreadMarker::new() {
        servo_agent_app_object::begins(main);
    }
    browser::set_up();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_liquid_glass::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, event| {
                    if event.state() == ShortcutState::Pressed {
                        quick::pressed(app);
                    }
                })
                .build(),
        )
        .register_uri_scheme_protocol(canvases::SCHEME, |_, request| canvases::frame(&request))
        .manage(servo::Servo::default())
        .manage(opened::Opened::default())
        .manage(brought::Waits::default())
        .manage(commands::Saves::default())
        .manage(look::Opened::default())
        .manage(terminals::Terminals::default())
        // A page that starts again knows nothing of the terminals it had.
        .on_page_load(|page, load| {
            if load.event() == PageLoadEvent::Started {
                page.state::<terminals::Terminals>().end(page.label());
                quick::records(page.label(), false);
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
            opened::opened,
            brought::brought,
            commands::choose_save,
            commands::saved,
            commands::choose_files,
            commands::copied_files,
            commands::drag,
            commands::open_link,
            commands::reach_canvas,
            commands::reveal,
            commands::edit,
            commands::look,
            commands::prefer,
            commands::fonts,
            commands::open_settings,
            commands::settings_opened,
            commands::settings_changed,
            commands::write_message,
            commands::show,
            commands::drawn,
            commands::notice_settings,
            notices::notifying,
            notices::allow_notices,
            notices::notify,
            notices::withdraw,
            quick::pass_on,
            quick::menu_bar,
            quick::quick_ground,
            quick::quick_open,
            quick::quick_hide,
            quick::quick_records,
            quick::quick_key,
            commands::quit,
            browser::browser_start,
            browser::browser_open,
            browser::browser_send,
            browser::browser_place,
            browser::browser_close,
            browser::browser_take,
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
            app.manage(std::sync::Mutex::new(look.clone()));
            // The app is whole without it.
            if let Err(error) = quick::set_up(app.handle(), &look) {
                eprintln!("There is no item in the menu bar: {error}");
            }
            brought::set_up(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            match event {
                // Sessions go on without a window, and the Dock brings it back.
                WindowEvent::CloseRequested { api, .. } if window.label() == look::MAIN => {
                    api.prevent_close();
                    let _ = window.hide();
                }
                // Making it takes long, so it is there for the next time.
                WindowEvent::CloseRequested { api, .. } if window.label() == look::SETTINGS => {
                    api.prevent_close();
                    let _ = look::close_settings(window);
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
                // The keys of a shortcut are pressed in the window that asks for them.
                WindowEvent::Focused(false) => quick::records(window.label(), false),
                WindowEvent::Destroyed => {
                    quick::records(window.label(), false);
                    let (app, label) = (window.app_handle().clone(), window.label().to_owned());
                    std::thread::spawn(move || app.state::<servo::Servo>().close(&label));
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("the app starts")
        .run(|app, event| match event {
            RunEvent::Opened { urls } => opened::hear(app, &urls),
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
