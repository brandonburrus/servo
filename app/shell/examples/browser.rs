//! The browser of the app in a window of its own, for `test/browser.py`. It takes one JSON object for each
//! line on its input, with the name of a call and what it is given, and writes what the page would hear.

#[path = "../src/browser/mod.rs"]
mod browser;

use serde_json::{Value, json};
use std::io::{BufRead, Write};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, ipc::Channel};

fn say(what: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{what}");
    let _ = out.flush();
}

fn call(app: &AppHandle, line: &Value) -> Result<(), String> {
    let wrong = |error: serde_json::Error| error.to_string();
    let tab = || line["tab"].as_str().unwrap_or_default().to_owned();
    match line["do"].as_str().unwrap_or_default() {
        "start" => {
            let heard = Channel::new(|body| {
                if let tauri::ipc::InvokeResponseBody::Json(text) = body {
                    say(&serde_json::from_str(&text)?);
                }
                Ok(())
            });
            let proxy = serde_json::from_value(line["proxy"].clone()).map_err(wrong)?;
            tauri::async_runtime::block_on(browser::browser_start(app.clone(), proxy, heard))
        }
        "open" => {
            let window = app.get_webview_window("main").ok_or("no window")?;
            let open = serde_json::from_value(line["open"].clone()).map_err(wrong)?;
            tauri::async_runtime::block_on(browser::browser_open(window, open))
        }
        "send" => browser::browser_send(app.clone(), tab(), vec![line["message"].to_string()]),
        "place" => {
            let place = serde_json::from_value(line["place"].clone()).map_err(wrong)?;
            browser::browser_place(app.clone(), tab(), place)
        }
        "close" => browser::browser_close(app.clone(), tab()),
        "take" => {
            let id = serde_json::from_value(line["id"].clone()).map_err(wrong)?;
            browser::browser_take(app.clone(), tab(), id, line["is_taken"] == true)
        }
        other => Err(format!("there is no {other}")),
    }
}

fn main() {
    browser::set_up();
    tauri::Builder::default()
        .setup(|app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External("about:blank".parse()?))
                .inner_size(900.0, 600.0)
                .position(40.0, 60.0)
                .build()?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    let line: Value = serde_json::from_str(&line).unwrap_or_default();
                    let answer = call(&handle, &line);
                    say(&json!({ "did": line["do"], "error": answer.err() }));
                }
                handle.exit(0);
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the app starts")
        .run(|_, event| {
            if let RunEvent::Exit = event {
                browser::stop();
                say(&json!({ "stopped": true }));
            }
        });
}
