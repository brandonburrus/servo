//! The terminals of each window. The page draws them, and names each with a number of its own.

use servo_agent_app_terminals::{Open, Said, Size, Terminal};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tauri::{
    Manager, State, WebviewWindow,
    ipc::{Channel, InvokeResponseBody},
};

type Answer<T> = Result<T, String>;
type All = HashMap<(String, u32), Arc<Terminal>>;

#[derive(Default)]
pub struct Terminals(Mutex<All>);

impl Terminals {
    fn all(&self) -> MutexGuard<'_, All> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn get(&self, window: &WebviewWindow, id: u32) -> Option<Arc<Terminal>> {
        self.all().get(&(window.label().to_owned(), id)).cloned()
    }
    /// End those of one window, whose page is gone.
    pub fn end(&self, window: &str) {
        self.all().retain(|(label, _), _| label != window);
    }
    pub fn end_all(&self) {
        self.all().clear();
    }
}

fn shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into())
}

/// The name of the owner's shell, which a terminal has until something runs in it.
#[tauri::command]
pub fn terminal_shell() -> String {
    let path = shell();
    path.rsplit('/').next().unwrap_or(&path).to_owned()
}

#[tauri::command]
pub async fn terminal_open(
    window: WebviewWindow,
    id: u32,
    folder: PathBuf,
    columns: u16,
    rows: u16,
    heard: Channel<InvokeResponseBody>,
) -> Answer<()> {
    let app = window.app_handle();
    let data = app.path().app_data_dir();
    let open = Open {
        shell: shell(),
        folder,
        size: Size { columns, rows },
        marks: data.map_err(|error| error.to_string())?.join("terminals"),
    };
    let told = move |it| {
        let _ = heard.send(match it {
            Said::Shows(it) => InvokeResponseBody::Raw(it),
            Said::Runs(it) => {
                InvokeResponseBody::Json(serde_json::json!({ "runs": it }).to_string())
            }
            Said::Over => InvokeResponseBody::Json(r#"{"over":true}"#.into()),
        });
    };
    let opened = tauri::async_runtime::spawn_blocking(move || Terminal::open(&open, told));
    let opened = opened.await.map_err(|error| error.to_string())?;
    let opened = opened.map_err(|error| error.to_string())?;
    let label = window.label().to_owned();
    app.state::<Terminals>()
        .all()
        .insert((label, id), Arc::new(opened));
    Ok(())
}

#[tauri::command]
pub fn terminal_write(window: WebviewWindow, all: State<'_, Terminals>, id: u32, text: String) {
    if let Some(it) = all.get(&window, id) {
        it.write(text.as_bytes());
    }
}

/// The page has shown what it was given, and can have more.
#[tauri::command]
pub fn terminal_taken(window: WebviewWindow, all: State<'_, Terminals>, id: u32) {
    if let Some(it) = all.get(&window, id) {
        it.taken();
    }
}

#[tauri::command]
pub fn terminal_resize(
    window: WebviewWindow,
    all: State<'_, Terminals>,
    id: u32,
    columns: u16,
    rows: u16,
) {
    if let Some(it) = all.get(&window, id) {
        it.resize(Size { columns, rows });
    }
}

#[tauri::command]
pub fn terminal_close(window: WebviewWindow, all: State<'_, Terminals>, id: u32) {
    all.all().remove(&(window.label().to_owned(), id));
}
