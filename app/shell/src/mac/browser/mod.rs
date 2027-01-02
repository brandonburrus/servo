//! The browser: Chromium as views of the app's window, driven by its developer protocol in this process.
//! The page has all of the logic. What Chromium shares with the app is only here.

mod chromium;
mod downloads;
mod pump;
mod quiet;

use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSEvent, NSEventType, NSView};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewWindow, ipc::Channel};

/// What the page is told.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Told {
    /// A tab is there.
    Opened {
        tab: String,
    },
    /// A line of the developer protocol.
    Said {
        tab: String,
        message: String,
    },
    /// The owner clicked or typed in it. What the developer protocol does is not told.
    Touched {
        tab: String,
    },
    /// A page wants another window for an address.
    Wants {
        tab: String,
        address: String,
        /// Whether somebody clicked or typed for it.
        by_click: bool,
    },
    /// The process of the page ended, and the tab is still there.
    Crashed {
        tab: String,
    },
    /// A page gives a file, of which nothing is kept before somebody says so.
    Gives {
        tab: String,
        id: u32,
        name: String,
        address: String,
        size: Option<i64>,
    },
    /// How far a file is that was taken.
    Writes {
        tab: String,
        id: u32,
        got: i64,
        size: Option<i64>,
        is: Writing,
        /// Its name in `~/.servo/browser/downloads`.
        file: String,
    },
    Closed {
        tab: String,
    },
    Failed {
        tab: String,
        why: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Writing {
    Loading,
    Done,
    Stopped,
}

#[derive(Clone, Deserialize)]
pub struct Proxy {
    address: String,
}

#[derive(Clone, Deserialize)]
pub struct Open {
    tab: String,
    address: String,
    /// The folder of its cookies and sign-ins below `~/.servo/browser/chromium`.
    profile: String,
    /// By which the proxy knows the profile.
    password: String,
    place: Place,
}

/// Where a tab is, from the top left of the window.
#[derive(Clone, Copy, Deserialize)]
pub struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    is_shown: bool,
}

/// Before anything of the app: Chromium needs the app object to be made for it.
pub fn set_up() {
    servo_agent_app_object::set_up(hears);
}

/// An event of the owner's, before the app has it.
fn hears(event: &NSEvent) {
    let kind = event.r#type();
    let is_click = matches!(
        kind,
        NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown
    );
    if !is_click && kind != NSEventType::KeyDown || !chromium::is_running() {
        return;
    }
    let Some(window) = MainThreadMarker::new().and_then(|main| event.window(main)) else {
        return;
    };
    let Some(all) = window.contentView() else {
        return;
    };
    let focus = window
        .firstResponder()
        .and_then(|it| it.downcast::<NSView>().ok());
    let touched = all.subviews().iter().find_map(|view| {
        let tab = chromium::tab_of(Retained::as_ptr(&view) as usize)?;
        let is_in_it = if is_click {
            let at = view.convertPoint_fromView(event.locationInWindow(), None);
            !view.isHidden() && view.mouse_inRect(at, view.bounds())
        } else {
            focus.as_ref().is_some_and(|it| it.isDescendantOf(&view))
        };
        is_in_it.then_some(tab)
    });
    if let Some(tab) = touched {
        chromium::tell(Told::Touched { tab });
    }
}

/// The view that Chromium knows by this number, with the one that it is in.
fn view(number: usize) -> Option<(Retained<NSView>, Retained<NSView>)> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    app.windows()
        .iter()
        .filter_map(|window| window.contentView())
        .find_map(|all| {
            let own = |it: &Retained<NSView>| Retained::as_ptr(it) as usize == number;
            Some((all.subviews().iter().find(own)?, all))
        })
}

fn remove(number: usize) {
    if let Some((view, _)) = view(number) {
        view.removeFromSuperview();
    }
}

fn place(number: usize, place: Place) {
    let Some((view, all)) = view(number) else {
        return;
    };
    // The page counts from the top, and AppKit from the bottom unless a view is turned over.
    let y = if all.isFlipped() {
        place.y
    } else {
        all.bounds().size.height - place.y - place.height
    };
    let frame = NSRect::new(
        NSPoint::new(place.x, y),
        NSSize::new(place.width, place.height),
    );
    if view.frame() != frame {
        view.setFrame(frame);
    }
    if view.isHidden() == place.is_shown {
        view.setHidden(!place.is_shown);
        chromium::is_hidden(number, !place.is_shown);
    }
}

type Answer = Result<(), String>;

/// Do something on the main thread, where all of Chromium is.
fn on_main(app: &AppHandle, work: impl FnOnce() + Send + 'static) -> Answer {
    app.run_on_main_thread(work)
        .map_err(|error| error.to_string())
}

/// Start Chromium, or only hear of it from now on when it runs already.
#[tauri::command]
pub async fn browser_start(
    app: AppHandle,
    proxy: Proxy,
    heard: Channel<Told>,
) -> Result<(), String> {
    let data = app
        .path()
        .home_dir()
        .map_err(|error| error.to_string())?
        .join(".servo/browser/chromium");
    let (done, answer) = std::sync::mpsc::channel();
    on_main(&app, move || {
        let _ = done.send(chromium::start(&data, &proxy.address, heard));
    })?;
    tauri::async_runtime::spawn_blocking(move || answer.recv())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn browser_open(window: WebviewWindow, open: Open) -> Answer {
    let app = window.app_handle().clone();
    on_main(&app, move || match window.ns_view() {
        Ok(parent) => chromium::open(open, parent as usize),
        Err(error) => chromium::tell(Told::Failed {
            tab: open.tab,
            why: error.to_string(),
        }),
    })
}

/// Lines of the developer protocol, in their order.
#[tauri::command]
pub fn browser_send(app: AppHandle, tab: String, messages: Vec<String>) -> Answer {
    on_main(&app, move || {
        for message in messages {
            chromium::send(&tab, &message);
        }
    })
}

#[tauri::command]
pub fn browser_place(app: AppHandle, tab: String, place: Place) -> Answer {
    on_main(&app, move || {
        if let Some(number) = chromium::view_of(&tab) {
            self::place(number, place);
        }
    })
}

#[tauri::command]
pub fn browser_close(app: AppHandle, tab: String) -> Answer {
    on_main(&app, move || chromium::close(&tab))
}

/// Have a file that a page gives, or stop it.
#[tauri::command]
pub fn browser_take(app: AppHandle, tab: String, id: u32, is_taken: bool) -> Answer {
    on_main(&app, move || downloads::take(&tab, id, is_taken))
}

/// Have macOS check Chromium's programs before they are needed.
pub fn warms() {
    let Some(kind) = std::env::var("SERVO_TRY").ok().filter(|it| it != "none") else { return };
    std::thread::spawn(move || {
        let Some(all) = std::env::current_exe().ok().and_then(|exe| Some(exe.ancestors().nth(2)?.join("Frameworks"))) else { return };
        let names: &[&str] = if kind == "one" { &[""] } else { &["", " (GPU)", " (Renderer)"] };
        let began = std::time::Instant::now();
        for name in names {
            let program = all.join(format!("Servo Helper{name}.app/Contents/MacOS/Servo Helper{name}"));
            let at = std::time::Instant::now();
            let done = std::process::Command::new(program).stdin(std::process::Stdio::null()).output();
            eprintln!("TRY warm{name} {} ms {done:?}", at.elapsed().as_millis());
        }
        eprintln!("TRY warm all {} ms", began.elapsed().as_millis());
    });
}

/// Before the app ends, or macOS reports a crash.
pub fn stop() {
    chromium::stop();
}
