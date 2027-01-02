//! The scripts of a project, for an app that runs them for its owner.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::redirect::Policy;
use serde_json::{Map, Value, json};
use servo_agent_core::browse::{Browse, BrowseError};
use servo_agent_plugin_sdk::protocol::rpc::{
    AddressTried, ListScripts, Scripts, SetScript, TryAddress,
};
use servo_agent_plugin_sdk::{EmptyResult, Error, ErrorCode, RpcError};

use super::workspaces::{Result, beside};
use super::{App, refusal};
use crate::scripts::{self, SHARED};

/// How long a server may take, since some build the first page when it is asked for.
const ANSWERS: Duration = Duration::from_secs(30);

pub(super) async fn list(app: Arc<App>, asked: ListScripts) -> Result<Scripts> {
    let places = Arc::clone(&app.places);
    beside(move || {
        let browse = places.browse(&asked.root)?;
        let read = |path: &str| browse.read(path).ok()?.text;
        Ok(Scripts::new(scripts::list(&browse.files(), &read)))
    })
    .await
}

pub(super) async fn set(app: Arc<App>, asked: SetScript) -> Result<EmptyResult> {
    let places = Arc::clone(&app.places);
    beside(move || {
        let browse = places.browse(&asked.root)?;
        let (mut file, was) = shared(&browse)?;
        change(&mut file, &asked)?;
        let text = serde_json::to_string_pretty(&file).unwrap_or_default();
        if was.is_none() {
            make_folder(browse.root())?;
        }
        browse.write(SHARED, &format!("{text}\n"), was.as_deref())?;
        Ok(EmptyResult::new())
    })
    .await
}

/// What the file says now, and its hash when there is one.
fn shared(browse: &Browse) -> Result<(Map<String, Value>, Option<String>)> {
    let content = match browse.read(SHARED) {
        Ok(content) => content,
        Err(BrowseError::Missing(_)) => return Ok((Map::new(), None)),
        Err(error) => return Err(error.into()),
    };
    let text = content.text.unwrap_or_default();
    match scripts::json(&text) {
        Some(Value::Object(file))
            if file.get("scripts").is_none_or(serde_json::Value::is_object) =>
        {
            Ok((file, content.sha256))
        }
        _ => Err(RpcError::of(
            ErrorCode::Invalid,
            format!("{SHARED} has no scripts that Servo can read"),
            "put the file right, or remove it",
        )),
    }
}

/// The one that it takes the place of keeps its place among the others.
fn change(file: &mut Map<String, Value>, asked: &SetScript) -> Result<()> {
    let invalid = |said: String| refusal(Error::Invalid(said));
    let new = asked.script.as_ref();
    let name = new.map(|it| it.name.trim());
    let command = new.map(|it| it.command.trim());
    if name.is_some_and(str::is_empty) || command.is_some_and(str::is_empty) {
        return Err(invalid("a script needs a name and a command".into()));
    }
    let before = file.remove("scripts").unwrap_or_else(|| json!({}));
    let Value::Object(before) = before else {
        return Ok(());
    };
    let was = asked.was.as_deref();
    if let Some(name) = name.filter(|name| was != Some(*name) && before.contains_key(*name)) {
        return Err(invalid(format!("there is a script called {name} already")));
    }
    let mut after = Map::new();
    let mut waiting = name.zip(command);
    for (own, value) in before {
        if was != Some(own.as_str()) {
            after.insert(own, value);
        } else if let Some((name, command)) = waiting.take() {
            after.insert(name.into(), command.into());
        }
    }
    if let Some((name, command)) = waiting {
        after.insert(name.into(), command.into());
    }
    file.insert("scripts".into(), Value::Object(after));
    Ok(())
}

/// A link in its place is refused when the file is written.
fn make_folder(root: &Path) -> Result<()> {
    let folder = root.join(Path::new(SHARED).parent().unwrap_or(Path::new("")));
    match fs::create_dir(&folder) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(refusal(Error::Other(
            format!("{} could not be made: {error}", folder.display()),
        ))),
        _ => Ok(()),
    }
}

pub(super) async fn try_address(_: Arc<App>, asked: TryAddress) -> Result<AddressTried> {
    let address = Url::parse(&asked.address)
        .ok()
        .filter(is_here)
        .ok_or_else(|| {
            let said = format!("{} is no server on this computer", asked.address);
            refusal(Error::Invalid(said))
        })?;
    // Nothing that it says leads to another computer.
    let stays = Policy::custom(
        |next| match is_here(next.url()) && next.previous().len() < 10 {
            true => next.follow(),
            false => next.stop(),
        },
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(stays)
        .timeout(ANSWERS)
        .build()
        .map_err(|error| refusal(Error::Other(error.to_string())))?;
    let Ok(answer) = client.get(address).header(ACCEPT, "text/html").send().await else {
        return Ok(AddressTried::default());
    };
    let kind = answer.headers().get(CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let is_page = answer.status().is_success() && kind.starts_with("text/html");
    Ok(AddressTried::new(true, is_page))
}

fn is_here(address: &Url) -> bool {
    matches!(address.scheme(), "http" | "https")
        && matches!(
            address.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        )
}
