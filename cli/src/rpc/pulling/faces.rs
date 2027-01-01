//! The pictures of the people whom GitHub names, for an app that may load nothing itself.
//!
//! An app names a login, and never an address: only what GitHub said about that login is asked.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::Value;
use servo_agent_plugin_sdk::protocol::attachment::Kind;
use servo_agent_plugin_sdk::protocol::rpc::Face;
use servo_agent_plugin_sdk::{GitHubReader, GitHubRepository};

use super::{FAILED, Kept};

/// How long a picture is taken for the one that somebody has.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// The most bytes of one.
const MOST: usize = 256 * 1024;
/// How many addresses are kept. Past that they begin anew, and each answer brings its own again.
const KNOWN_MOST: usize = 5000;

/// Where the pictures are that GitHub told of, and those that were asked for.
#[derive(Default)]
pub(super) struct Faces {
    /// By host and login.
    known: Mutex<HashMap<(String, String), String>>,
    read: Kept<String, Face>,
}

/// A login as both APIs of GitHub have it: REST names an app as a person would type it.
fn plain(login: &str) -> String {
    login.strip_suffix("[bot]").unwrap_or(login).to_owned()
}

/// Each login in `said` with the address of its picture.
fn told<'a>(said: &'a Value, each: &mut impl FnMut(&'a str, &'a str)) {
    match said {
        Value::Object(fields) => {
            let address = fields.get("avatarUrl").or_else(|| fields.get("avatar_url"));
            let login = fields.get("login").and_then(Value::as_str);
            if let (Some(login), Some(address)) = (login, address.and_then(Value::as_str)) {
                each(login, address);
            }
            fields.values().for_each(|one| told(one, each));
        }
        Value::Array(all) => all.iter().for_each(|one| told(one, each)),
        _ => {}
    }
}

impl Faces {
    pub(super) fn forget(&self) {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        known.clear();
        self.read.forget();
    }

    /// `said`, an answer about `of`, once it is kept where the pictures are that it tells of.
    pub(super) fn learned(&self, of: &GitHubRepository, said: Value) -> Value {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if known.len() > KNOWN_MOST {
            known.clear();
        }
        told(&said, &mut |login, address| {
            known.insert((of.host.clone(), plain(login)), address.to_owned());
        });
        drop(known);
        said
    }

    /// The picture of `login`, or an empty answer when there is none to show.
    pub(super) async fn get(&self, reader: &dyn GitHubReader, login: &str) -> Face {
        let Some(of) = reader.repository().await else {
            return Face::default();
        };
        let address = {
            let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            known.get(&(of.host, plain(login))).cloned()
        };
        let Some(address) = address else {
            return Face::default();
        };
        let ask = async {
            let bytes = reader.face(&address, MOST).await.ok();
            let face = bytes.and_then(|bytes| drawn(&bytes));
            let lasts = if face.is_some() { FRESH } else { FAILED };
            (lasts, face.unwrap_or_default())
        };
        self.read.get(address.clone(), false, ask).await
    }
}

/// `bytes`, if they are a picture that an app draws.
fn drawn(bytes: &[u8]) -> Option<Face> {
    let kind = Kind::sniff(bytes)?;
    if !matches!(kind, Kind::Png | Kind::Jpeg | Kind::Gif | Kind::Webp) {
        return None;
    }
    let mut face = Face::default();
    face.data_b64 = Some(BASE64.encode(bytes));
    face.media_type = Some(kind.media_type().to_owned());
    Some(face)
}

#[cfg(test)]
mod tests;
