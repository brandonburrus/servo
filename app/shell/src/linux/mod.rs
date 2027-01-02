//! All of the shell that Linux alone has or wants in its own way, with the same functions as `mac`.

pub mod files;
pub mod notices;
mod sandbox;
pub mod updates;
pub mod window;

pub use files::{copied_files, edit_file, fonts, open_link, own_servo, show_file};
pub use window::{appears, dressed, reveal, settings_made};

use crate::{
    look::{self, Look},
    opened,
};
use gtk::prelude::*;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Builder, Manager, Url, Window, WindowEvent, Wry};

/// Before anything else of the app. It ends here when it may not go on.
pub fn begin(app: Builder<Wry>) -> Builder<Wry> {
    let folder = folder(std::env::args_os().skip(1).map(PathBuf::from).collect());
    if let Err(problem) = folder.and_then(|_| sandbox::begin()) {
        refuse(&problem);
    }
    // It has to be the first one, since a second start of the app gets no further than this.
    app.plugin(tauri_plugin_single_instance::init(
        |app, arguments, from| {
            let all = arguments.into_iter().skip(1).map(PathBuf::from).collect();
            opens(app, all, Path::new(&from));
            look::front(app);
        },
    ))
}

/// Say why the app can't run, also to who started it from the desktop, and end it. Only on the main thread.
fn refuse(problem: &str) -> ! {
    eprintln!("{problem}");
    if gtk::init().is_ok() {
        // A newer GTK reads each picture in a sandbox, also those of a title bar, and ends the program where
        // that fails. So there is none in this window, since a missing sandbox may be what it is about.
        let said = gtk::Window::new(gtk::WindowType::Toplevel);
        said.set_title("Servo");
        said.set_decorated(false);
        said.set_position(gtk::WindowPosition::Center);
        said.set_border_width(24);
        let parts = gtk::Box::new(gtk::Orientation::Vertical, 24);
        let text = gtk::Label::new(Some(problem));
        text.set_line_wrap(true);
        text.set_max_width_chars(60);
        text.set_xalign(0.0);
        text.set_selectable(true);
        let close = gtk::Button::with_label("Close");
        close.set_halign(gtk::Align::End);
        close.connect_clicked(|_| gtk::main_quit());
        parts.add(&text);
        parts.add(&close);
        said.add(&parts);
        said.connect_delete_event(|_, _| {
            gtk::main_quit();
            gtk::glib::Propagation::Stop
        });
        said.connect_key_press_event(|_, key| {
            if key.keyval() == gtk::gdk::keys::constants::Escape {
                gtk::main_quit();
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        said.show_all();
        close.grab_focus();
        gtk::main();
    }
    std::process::exit(2);
}

/// The app takes one folder and nothing else, since Tauri and WebKit read arguments too.
fn folder(arguments: Vec<PathBuf>) -> Result<Option<PathBuf>, String> {
    match arguments.as_slice() {
        [] => Ok(None),
        [one] if !one.as_os_str().as_encoded_bytes().starts_with(b"-") => {
            // Another start of the app is told its name as text.
            if one.is_dir() && one.to_str().is_some() {
                return Ok(Some(one.clone()));
            }
            Err(format!(
                "{} is not a folder that Servo can open",
                one.display()
            ))
        }
        _ => Err("servo-app takes one folder to open, and nothing else".into()),
    }
}

/// Have the folder among `arguments` opened, which another process may have been given in its folder `from`.
fn opens(app: &AppHandle, arguments: Vec<PathBuf>, from: &Path) {
    let folder = folder(arguments).ok().flatten().map(|it| from.join(it));
    let folder = folder.and_then(|it| it.canonicalize().ok());
    let url = folder.and_then(|it| Url::from_file_path(it).ok());
    opened::hear(app, url.as_slice());
}

pub fn before_window(app: &AppHandle, _: &Look) -> tauri::Result<()> {
    let from = std::env::current_dir().unwrap_or_default();
    let all = std::env::args_os().skip(1).map(PathBuf::from).collect();
    opens(app, all, &from);
    Ok(())
}

pub fn after_window(app: &AppHandle, _: &Look) -> tauri::Result<()> {
    std::thread::spawn(|| {
        if !sandbox::holds() {
            sandbox::replace();
        }
    });
    notices::hear(app);
    if let Some(window) = app.get_webview_window(look::MAIN) {
        window::comes_back(&window)?;
    }
    Ok(())
}

pub fn follow(_: &AppHandle, _: &Look, _: &Look) {}

pub fn starts_again(_: &str) {}

pub fn hears(window: &Window, event: &WindowEvent) {
    if window.label() != look::MAIN {
        return;
    }
    match event {
        // The page lets its `servo rpc` go and then quits. It asks first when something runs in a terminal.
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            window::asks_to_close(window);
        }
        WindowEvent::Resized(_) => window::sized(window),
        _ => {}
    }
}

pub fn leaves() {
    window::keep_size();
}

pub fn end() {
    notices::clear();
    updates::end();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_takes_one_folder_and_no_switch() {
        let of = |all: &[&str]| folder(all.iter().map(PathBuf::from).collect());
        assert_eq!(of(&[]), Ok(None));
        assert_eq!(of(&["src"]), Ok(Some("src".into())));
        for wrong in [
            &["--inspect"][..],
            &["-"],
            &["src", "src"],
            &["Cargo.toml"],
            &["nowhere"],
        ] {
            assert!(of(wrong).is_err(), "{wrong:?}");
        }
    }
}
