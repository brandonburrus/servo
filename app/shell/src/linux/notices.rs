//! Notifications through the desktop's own service, `org.freedesktop.Notifications`. The page decides what they say
//! and what an answer does.

use crate::look::MAIN;
use gtk::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Mutex, MutexGuard, PoisonError},
};
use tauri::{AppHandle, Emitter, async_runtime::spawn_blocking};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// The name of a click on the notification itself, which the service gives it.
const ITSELF: &str = "default";
/// The page's name for what it says as it goes, which stays there after it.
const STAYS: &str = "goes-on";
/// How long the service may take to start and answer, in milliseconds.
const ANSWERS: i32 = 5_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    id: String,
    title: String,
    body: String,
    acts: Vec<Act>,
}

#[derive(Deserialize)]
struct Act {
    id: String,
    name: String,
}

#[derive(Clone, Serialize)]
struct Acted {
    id: String,
    /// `None` for a click on the notification itself.
    act: Option<String>,
}

/// Those that are shown: the service's number, and the page's name.
static SHOWN: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);
/// The page's names of those that are on their way to the service, which may have to be started first.
static COMING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn coming() -> MutexGuard<'static, BTreeSet<String>> {
    COMING.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Shown(MutexGuard<'static, Option<HashMap<u32, String>>>);

impl Shown {
    fn all() -> Self {
        Self(SHOWN.lock().unwrap_or_else(PoisonError::into_inner))
    }
    fn map(&mut self) -> &mut HashMap<u32, String> {
        self.0.get_or_insert_default()
    }
    fn number(&mut self, name: &str) -> Option<u32> {
        let found = self.map().iter().find(|(_, it)| *it == name);
        found.map(|(number, _)| *number)
    }
}

fn call(method: &str, given: Option<&glib::Variant>) -> Result<glib::Variant, glib::Error> {
    let bus = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>)?;
    let flags = gio::DBusCallFlags::NONE;
    let none = None::<&gio::Cancellable>;
    bus.call_sync(
        Some(SERVICE),
        PATH,
        SERVICE,
        method,
        given,
        None,
        flags,
        ANSWERS,
        none,
    )
}

/// What the service can show, or nothing when there is none.
fn abilities() -> Option<Vec<String>> {
    Some(
        call("GetCapabilities", None)
            .ok()?
            .get::<(Vec<String>,)>()?
            .0,
    )
}

/// Whether anything shows a notification. Whether the owner turned those of Servo off, no desktop says.
#[tauri::command]
pub async fn notifying() -> Option<&'static str> {
    let can = spawn_blocking(abilities).await.ok()?;
    can.map(|_| "on")
}

/// `text` for a service that may take marks in it for bold or a link.
fn plain(text: &str, has_marks: bool) -> String {
    if !has_marks {
        return text.to_owned();
    }
    glib::markup_escape_text(text).into()
}

#[tauri::command]
pub async fn notify(notice: Notice) -> Result<(), String> {
    coming().insert(notice.id.clone());
    spawn_blocking(move || show(notice))
        .await
        .map_err(|error| error.to_string())?
}

fn show(notice: Notice) -> Result<(), String> {
    let can = abilities().ok_or("nothing shows notifications here")?;
    let can = |what: &str| can.iter().any(|it| it == what);
    let mut acts = Vec::new();
    if can("actions") && !notice.acts.is_empty() {
        acts.extend([ITSELF.to_owned(), "Open".to_owned()]);
        for act in notice.acts {
            acts.extend([act.id, act.name]);
        }
    }
    let hints = HashMap::from([
        // A higher one stays on the screen until somebody closes it, also where the owner wants quiet.
        ("urgency", 1u8.to_variant()),
        ("desktop-entry", "dev.getservo.app".to_variant()),
    ]);
    let body = plain(&notice.body, can("body-markup"));
    let given = (
        "Servo",
        0u32,
        "dev.getservo.app",
        notice.title,
        body,
        acts,
        hints,
        -1i32,
    );
    // Held until the number is known, since an answer can come at once.
    let mut shown = Shown::all();
    if !coming().remove(&notice.id) {
        // It was withdrawn meanwhile.
        return Ok(());
    }
    let number = call("Notify", Some(&given.to_variant())).map_err(|error| error.to_string())?;
    let (number,) = number.get::<(u32,)>().ok_or("the answer has no number")?;
    shown.map().insert(number, notice.id);
    Ok(())
}

#[tauri::command]
pub async fn withdraw(id: String) {
    let _ = spawn_blocking(move || {
        coming().remove(&id);
        let number = Shown::all().number(&id);
        if let Some(number) = number {
            close(number);
        }
    })
    .await;
}

fn close(number: u32) {
    Shown::all().map().remove(&number);
    let _ = call("CloseNotification", Some(&(number,).to_variant()));
}

/// Take all away, since nothing hears an answer to one of an app that is gone.
pub fn clear() {
    let all: Vec<u32> = {
        let mut shown = Shown::all();
        let left = shown.map().iter().filter(|(_, name)| *name != STAYS);
        left.map(|(number, _)| *number).collect()
    };
    all.into_iter().for_each(close);
}

/// Hear what the owner does with one, from now on. Only on the main thread, where GTK brings what the bus says.
pub fn hear(app: &AppHandle) {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
        return;
    };
    for member in ["ActionInvoked", "NotificationClosed"] {
        let app = app.clone();
        let hearing = bus.subscribe_to_signal(
            Some(SERVICE),
            Some(SERVICE),
            Some(member),
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |it| heard(&app, it.signal_name, it.parameters),
        );
        // For as long as the app runs.
        std::mem::forget(hearing);
    }
}

/// Every app on the bus hears of each one, so those of others are left.
fn heard(app: &AppHandle, member: &str, told: &glib::Variant) {
    if member == "NotificationClosed" {
        if let Some((number, _)) = told.get::<(u32, u32)>() {
            Shown::all().map().remove(&number);
        }
        return;
    }
    let Some((number, act)) = told.get::<(u32, String)>() else {
        return;
    };
    // Most services say that it is closed after this.
    let Some(id) = Shown::all().map().get(&number).cloned() else {
        return;
    };
    let act = (act != ITSELF).then_some(act);
    let _ = app.emit_to(MAIN, "acted", Acted { id, act });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_in_a_text_are_shown_and_not_followed() {
        let text = "<b>Fix</b> a & b";
        assert_eq!(plain(text, true), "&lt;b&gt;Fix&lt;/b&gt; a &amp; b");
        assert_eq!(plain(text, false), text);
    }
}
