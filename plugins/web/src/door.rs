//! What a connection has to say before anything else is read from it.

use std::io;
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::base64;
use crate::browsers::{Browser, Browsers};
use crate::code::Codes;
use crate::passkey::Used;
use crate::signed::{Does, Signed};

/// How long what a browser says at the door can be.
const SAID_MOST: usize = 4096;

/// The first thing on a connection: what the browser has to sign.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Asked {
    /// Good for this connection and for one answer.
    pub challenge: String,
    /// The ID of this Servo. A page signs only for the one that let it in.
    pub servo: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case", deny_unknown_fields)]
enum Said {
    SignIn {
        code: String,
        key: String,
        name: String,
        signature: String,
    },
    Connect {
        browser: String,
        signature: String,
    },
}

/// What the browser hears back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// It is in, and known by this ID from now on.
    Welcome {
        browser: String,
    },
    /// Its key is good, and it has to give the password. It is not in yet.
    Password {
        browser: String,
        /// How many it can try.
        left: u32,
        /// Whether it gave this one before and was away since.
        away: bool,
    },
    /// Its key is good, and its owner has to use the passkey. It is not in yet.
    Passkey {
        browser: String,
        /// Which one.
        passkey: String,
        /// What to have it sign.
        challenge: String,
        /// How many passwords can be tried in its place, when there is one. Without it a code
        /// from the terminal does, and takes the passkey away.
        #[serde(skip_serializing_if = "Option::is_none")]
        left: Option<u32>,
    },
    Refused(Refused),
}

/// What a browser says to [`Answer::Password`] and [`Answer::Passkey`].
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Gives {
    Password(String),
    Passkey(Used),
    Code(String),
}

impl Gives {
    pub(crate) fn read(said: &str) -> Option<Self> {
        (said.len() <= SAID_MOST).then(|| serde_json::from_str(said).ok())?
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refused {
    /// The code is wrong, used, or too old, and which of these it is stays unsaid.
    Code,
    /// The browser is not known, or not at this address, or did not sign.
    Browser,
    /// That was not its passkey.
    Passkey,
    /// It gave too many wrong passwords, and is forgotten.
    Password,
    /// What it said could not be read.
    Unreadable,
    /// It would be let in, and could not be kept.
    Failed,
    /// As many pages are open as there can be.
    Full,
}

/// Who came in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Known {
    pub(crate) browser: Browser,
    /// Whether it signed in just now.
    pub(crate) is_new: bool,
}

/// One connection that nobody is known on yet. It has one try.
#[derive(Debug)]
pub(crate) struct Door {
    challenge: [u8; 32],
    address: String,
}

impl Door {
    /// The door for a page at `address`, its scheme, name, and port, which has to be checked
    /// against the connection's `Origin` and `Host` already.
    ///
    /// # Errors
    ///
    /// When the system gives no random bytes.
    pub(crate) fn new(address: impl Into<String>) -> io::Result<Self> {
        let mut challenge = [0; 32];
        getrandom::fill(&mut challenge).map_err(io::Error::other)?;
        Ok(Self {
            challenge,
            address: address.into(),
        })
    }

    /// What to ask the browser.
    pub(crate) fn asks(&self, browsers: &Browsers) -> Asked {
        Asked {
            challenge: base64::encode(&self.challenge),
            servo: browsers.servo().to_owned(),
        }
    }

    /// Hear the one answer of the browser, and say who it is.
    ///
    /// # Errors
    ///
    /// When the browser stays outside.
    pub(crate) fn hear(
        self,
        said: &str,
        browsers: &Browsers,
        codes: &Codes,
        now: (Instant, SystemTime),
        is_here: impl Fn(&str) -> bool,
    ) -> Result<Known, Refused> {
        if said.len() > SAID_MOST {
            return Err(Refused::Unreadable);
        }
        let signed = |does| Signed {
            servo: browsers.servo(),
            address: &self.address,
            challenge: &self.challenge,
            does,
        };
        match serde_json::from_str(said).map_err(|_| Refused::Unreadable)? {
            Said::SignIn {
                code,
                key,
                name,
                signature,
            } => {
                let key = base64::decode(&key).ok_or(Refused::Unreadable)?;
                let signature = base64::decode(&signature).ok_or(Refused::Unreadable)?;
                if !signed(Does::SignIn {
                    code: &code,
                    key: &key,
                })
                .is_by(&key, &signature)
                {
                    return Err(Refused::Code);
                }
                codes
                    .take(&code, now.0, |by| {
                        browsers.add(&name, &key, &self.address, by, now.1)
                    })
                    .ok_or(Refused::Code)?
                    .map(|browser| Known {
                        browser,
                        is_new: true,
                    })
                    .map_err(|_| Refused::Failed)
            }
            Said::Connect { browser, signature } => {
                let signature = base64::decode(&signature).ok_or(Refused::Unreadable)?;
                let known = browsers.find(&browser, now.1).ok_or(Refused::Browser)?;
                let key = base64::decode(&known.key).ok_or(Refused::Browser)?;
                if known.address != self.address || !signed(Does::Connect).is_by(&key, &signature) {
                    return Err(Refused::Browser);
                }
                // One that has to give more was not there before it did, or it would
                // only have to come twice.
                if browsers
                    .asks(&known.id, now.1, is_here(&known.id))
                    .is_some()
                {
                    return Ok(Known {
                        browser: known,
                        is_new: false,
                    });
                }
                // It can have been forgotten a moment ago.
                match browsers.see(&known.id, now.1) {
                    Ok(true) => Ok(Known {
                        browser: known,
                        is_new: false,
                    }),
                    Ok(false) => Err(Refused::Browser),
                    Err(_) => Err(Refused::Failed),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
