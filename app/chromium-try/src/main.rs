//! Shows whether Chromium can be a view in a Tauri app. It takes one JSON object for each line on
//! its input and answers the same way, so a test can drive it. It opens no port.
#![cfg(target_os = "macos")]

mod chromium;
mod nsapp;
mod pump;

use std::io::{BufRead, Write};

use objc2::rc::Retained;
use objc2_app_kit::NSView;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

pub fn say(what: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{what}");
    let _ = out.flush();
}

fn text(line: &Value, name: &str) -> String {
    line[name].as_str().unwrap_or_default().to_owned()
}

/// Takes a view out of its window, which ends it when nothing else holds it.
pub fn remove(view: usize) {
    if let Some(view) = unsafe { Retained::retain(view as *mut NSView) } {
        view.removeFromSuperview();
    }
}

fn act(app: &AppHandle, line: &Value) {
    match line["do"].as_str().unwrap_or_default() {
        "start" => chromium::start(chromium::Start {
            bundle: text(line, "bundle").into(),
            as_main_bundle: line["as_main_bundle"].as_bool().unwrap_or(true),
            data: text(line, "data").into(),
            proxy: text(line, "proxy"),
            quiet: line["quiet"].as_bool().unwrap_or(true),
            unload: line["unload"].as_bool().unwrap_or(false),
            net_log: line["net_log"].as_str().map(Into::into),
        }),
        "open" => {
            let window = app.get_webview_window("main").expect("the window");
            let bounds = std::array::from_fn(|at| line["bounds"][at].as_i64().unwrap_or(0) as i32);
            chromium::open(chromium::Open {
                tab: text(line, "tab"),
                address: text(line, "address"),
                profile: text(line, "profile"),
                password: text(line, "password"),
                quiet: line["quiet"].as_bool().unwrap_or(true),
                data: text(line, "data").into(),
                parent: window.ns_view().expect("its view") as usize,
                bounds,
            });
        }
        "cdp" => chromium::tell(&text(line, "tab"), &line["message"]),
        "close" => chromium::close(&text(line, "tab")),
        "move" => {
            let Some(view) = chromium::view(&text(line, "tab")) else { return };
            let at = |at: usize| line["bounds"][at].as_f64().unwrap_or(0.0);
            let view = unsafe { Retained::retain(view as *mut NSView) }.expect("a view");
            view.setFrame(NSRect::new(NSPoint::new(at(0), at(1)), NSSize::new(at(2), at(3))));
        }
        "quit" => app.exit(0),
        other => say(json!({ "event": "unknown", "do": other })),
    }
}

fn main() {
    nsapp::set_up();
    tauri::Builder::default()
        .setup(|app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("Chromium Try")
                .inner_size(900.0, 600.0)
                .position(40.0, 60.0)
                .build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    let Ok(line) = serde_json::from_str::<Value>(&line) else { continue };
                    let app = handle.clone();
                    let _ = handle.run_on_main_thread(move || act(&app, &line));
                }
                handle.exit(0);
            });
            say(json!({ "event": "window", "class": nsapp::class_now() }));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the app starts")
        .run(|_, event| {
            if let RunEvent::Exit = event {
                chromium::stop();
            }
        });
}
