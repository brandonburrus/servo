//! The windows around the page. It runs `servo rpc`, keeps a few small files, and shows the menus. What
//! the page may ask of it is all in `commands`.

mod canvases;
mod commands;
#[cfg(target_os = "linux")]
mod linux;
mod look;
#[cfg(target_os = "macos")]
mod mac;
mod opened;
mod servo;
mod shell_env;
mod terminals;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use mac as system;
use tauri::{Manager, RunEvent, WindowEvent, webview::PageLoadEvent};

fn main() {
    system::begin(tauri::Builder::default())
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol(canvases::SCHEME, |_, request| canvases::frame(&request))
        .manage(servo::Servo::default())
        .manage(opened::Opened::default())
        .manage(commands::Saves::default())
        .manage(look::Opened::default())
        .manage(terminals::Terminals::default())
        // A page that starts again knows nothing of the terminals it had.
        .on_page_load(|page, load| {
            if load.event() == PageLoadEvent::Started {
                page.state::<terminals::Terminals>().end(page.label());
                system::starts_again(page.label());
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
            #[cfg(target_os = "macos")]
            mac::brought::brought,
            commands::choose_save,
            commands::saved,
            commands::choose_files,
            commands::copied_files,
            #[cfg(target_os = "macos")]
            mac::files::drag,
            #[cfg(target_os = "macos")]
            mac::apps::apps,
            #[cfg(target_os = "macos")]
            mac::apps::open_in,
            #[cfg(target_os = "macos")]
            mac::apps::choose_app,
            commands::open_link,
            commands::reach_canvas,
            commands::reach_sites,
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
            #[cfg(target_os = "macos")]
            mac::files::notice_settings,
            #[cfg(target_os = "macos")]
            mac::files::microphone_settings,
            #[cfg(target_os = "macos")]
            mac::notices::notifying,
            #[cfg(target_os = "macos")]
            mac::notices::allow_notices,
            #[cfg(target_os = "macos")]
            mac::notices::notify,
            #[cfg(target_os = "macos")]
            mac::notices::withdraw,
            #[cfg(target_os = "macos")]
            mac::quick::pass_on,
            #[cfg(target_os = "macos")]
            mac::quick::menu_bar,
            #[cfg(target_os = "macos")]
            mac::quick::quick_open,
            #[cfg(target_os = "macos")]
            mac::quick::quick_hide,
            #[cfg(target_os = "macos")]
            mac::quick::quick_records,
            #[cfg(target_os = "macos")]
            mac::quick::quick_key,
            commands::quit,
            #[cfg(target_os = "macos")]
            mac::browser::browser_nears,
            #[cfg(target_os = "macos")]
            mac::browser::browser_start,
            #[cfg(target_os = "macos")]
            mac::browser::browser_open,
            #[cfg(target_os = "macos")]
            mac::browser::browser_send,
            #[cfg(target_os = "macos")]
            mac::browser::browser_place,
            #[cfg(target_os = "macos")]
            mac::browser::browser_close,
            #[cfg(target_os = "macos")]
            mac::browser::browser_take,
            #[cfg(target_os = "macos")]
            mac::window::close_window,
            #[cfg(target_os = "linux")]
            linux::window::window_press,
            #[cfg(target_os = "linux")]
            linux::notices::notifying,
            #[cfg(target_os = "linux")]
            linux::notices::notify,
            #[cfg(target_os = "linux")]
            linux::notices::withdraw,
            #[cfg(target_os = "linux")]
            linux::updates::update_found,
            #[cfg(target_os = "linux")]
            linux::updates::update_install,
            #[cfg(target_os = "linux")]
            linux::updates::start_again,
            terminals::terminal_shell,
            terminals::terminal_open,
            terminals::terminal_write,
            terminals::terminal_taken,
            terminals::terminal_resize,
            terminals::terminal_close,
        ])
        .setup(|app| {
            let look = look::Look::load(app.handle());
            system::before_window(app.handle(), &look)?;
            let window = look::window(app.handle())?;
            look.scale(&window);
            look.color(app.handle());
            app.manage(std::sync::Mutex::new(look.clone()));
            system::after_window(app.handle(), &look)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            system::hears(window, event);
            match event {
                // Making it takes long, so it is there for the next time.
                WindowEvent::CloseRequested { api, .. } if window.label() == look::SETTINGS => {
                    api.prevent_close();
                    let _ = look::close_settings(window);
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
            #[cfg(target_os = "macos")]
            RunEvent::Opened { urls } => opened::hear(app, &urls),
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => look::front(app),
            RunEvent::Exit => {
                app.state::<terminals::Terminals>().end_all();
                system::end();
            }
            _ => {}
        });
}
