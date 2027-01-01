//! Notifications of macOS. The page decides what they say and what an answer does.

use mac_usernotifications::{
    Action, AuthorizationStatus, Notification, block_on, close_delivered,
    get_delivered_notification_ids, get_notification_settings, request_auth,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf};
use tauri::{AppHandle, Emitter, Manager, async_runtime::spawn};

use crate::look::MAIN;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    id: String,
    title: String,
    body: String,
    kind: Option<Kind>,
    is_loud: bool,
    acts: Vec<Act>,
}

/// What the session calls the owner for. macOS shows the app's own icon on each notification, so a picture says it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Question,
    Plan,
    Permission,
    Error,
}

impl Kind {
    /// It is inside the app, from where macOS copies it. It would move any other file away.
    fn picture(&self, app: &AppHandle) -> Option<PathBuf> {
        let name = match self {
            Self::Question => "question",
            Self::Plan => "plan",
            Self::Permission => "permission",
            Self::Error => "error",
        };
        let path = app.path().resource_dir().ok()?;
        Some(path.join("notices").join(name).with_extension("png"))
    }
}

#[derive(Deserialize)]
struct Act {
    id: String,
    name: String,
    hint: Option<String>,
    send: Option<String>,
}

#[derive(Clone, Serialize)]
struct Acted {
    id: String,
    /// `None` for a click on the notification itself.
    act: Option<String>,
    text: Option<String>,
}

/// `None` when this is not a bundle, which macOS shows nothing for.
#[tauri::command]
pub async fn notifying() -> Option<&'static str> {
    let settings = get_notification_settings().await.ok()?;
    Some(match settings.authorization_status {
        AuthorizationStatus::NotDetermined => "unasked",
        AuthorizationStatus::Denied => "off",
        _ => "on",
    })
}

#[tauri::command]
pub async fn allow_notices() -> Option<&'static str> {
    let _ = request_auth().await;
    notifying().await
}

#[tauri::command]
pub async fn notify(app: AppHandle, notice: Notice) -> Result<(), String> {
    let mut acts = HashMap::new();
    let mut it = Notification::new()
        .id(&notice.id)
        .title(&notice.title)
        .message(&notice.body);
    if let Some(picture) = notice.kind.and_then(|kind| kind.picture(&app)) {
        it = it.image_path(picture.display());
    }
    if notice.is_loud {
        it = it.default_sound();
    }
    for (at, act) in notice.acts.into_iter().enumerate() {
        // macOS keeps one set of buttons for each set of names, so the name has all that a button shows.
        let name = format!("{at} {} {}", act.id, act.name);
        it = it.action(match (&act.hint, &act.send) {
            (Some(hint), Some(send)) => Action::reply(&name, &act.name, send, hint),
            _ => Action::button(&name, &act.name),
        });
        acts.insert(name, act.id);
    }
    let sent = it.send().await.map_err(|error| error.to_string())?;
    if acts.is_empty() {
        // The package would ask macOS twice a second whether it is still there.
        return Ok(());
    }
    spawn(async move {
        let Ok(answer) = sent.response().await else {
            return;
        };
        let act = acts.remove(&answer.action_identifier);
        if act.is_none() && !answer.is_default_action() {
            return;
        }
        let _ = app.emit_to(
            MAIN,
            "acted",
            Acted {
                id: answer.notification_id,
                act,
                text: answer.reply_text,
            },
        );
    });
    Ok(())
}

#[tauri::command]
pub async fn withdraw(id: String) {
    close_delivered(&id).await;
}

/// Take all away, since nothing hears an answer to one of an app that is gone.
pub fn clear() {
    if mac_usernotifications::check_bundle().is_err() {
        return;
    }
    block_on(async {
        for id in get_delivered_notification_ids().await {
            close_delivered(&id).await;
        }
    });
}
