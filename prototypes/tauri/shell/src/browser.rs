//! What the page can ask of the browser that lies under it.

use serde::{Deserialize, Serialize};
use servo_agent_tauri_browser as browser;
use std::{cell::RefCell, rc::Rc};
use tauri::{AppHandle, Manager, ipc::Channel};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    address: String,
    title: String,
    is_loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    problem: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Opening {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
    is_shown: bool,
    is_covered: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Back,
    Forward,
    Reload,
    Stop,
}

thread_local! {
    /// The last place that the page named, for a browser that is only now made.
    static PLACE: RefCell<Option<Opening>> = const { RefCell::new(None) };
    static HEARD: Rc<RefCell<Option<Channel<Seen>>>> = Rc::default();
}

// None of these is async, so that they run on the main thread.

#[tauri::command]
pub fn browser_open(app: AppHandle, address: String, seen: Channel<Seen>) -> Result<(), String> {
    let folder = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    let own = std::env::current_exe().map_err(|error| error.to_string())?;
    let name = "Servo Tauri Helper";
    let helper = own
        .parent()
        .ok_or("The app is not in a folder")?
        .join(format!("../Frameworks/{name}.app/Contents/MacOS/{name}"));
    let options = browser::Options {
        folder: folder.join("browser"),
        helper: helper
            .canonicalize()
            .map_err(|_| "Chromium is not in this app")?,
        background: 0xffff_ffff,
    };
    let heard = HEARD.with(Rc::clone);
    heard.replace(Some(seen));
    let tell = move |it: browser::Seen| {
        if let Some(channel) = heard.borrow().as_ref() {
            let _ = channel.send(Seen {
                address: it.address,
                title: it.title,
                is_loading: it.is_loading,
                can_go_back: it.can_go_back,
                can_go_forward: it.can_go_forward,
                problem: it.problem,
            });
        }
    };
    browser::open(&address, &options, tell)?;
    PLACE.with_borrow(|it| it.map(put));
    Ok(())
}

fn put(it: Opening) {
    browser::place(browser::Place {
        x: it.x,
        y: it.y,
        width: it.width,
        height: it.height,
        radius: it.radius,
        is_shown: it.is_shown,
        is_covered: it.is_covered,
    });
}

#[tauri::command]
pub fn browser_place(place: Opening) {
    PLACE.set(Some(place));
    put(place);
}

#[tauri::command]
pub fn browser_step(step: Step) {
    browser::step(&match step {
        Step::Back => browser::Step::Back,
        Step::Forward => browser::Step::Forward,
        Step::Reload => browser::Step::Reload,
        Step::Stop => browser::Step::Stop,
    });
}
