//! The pictures that the commands of one `bash` call hand to the model.

use std::sync::{Mutex, PoisonError};

use servo_agent_sdk::{Attachment, Error, PictureHost, Result};

use crate::attachment::part;
use crate::config::Part;

/// The most pictures one call may hand over.
const MOST: usize = 4;

/// Holds what the commands of a call hand over until the call is done.
#[derive(Debug)]
pub(crate) struct Pictures(Mutex<Held>);

#[derive(Debug)]
enum Held {
    /// None is taken, and why.
    Refused(String),
    Taken(Vec<Attachment>),
}

impl Default for Pictures {
    fn default() -> Self {
        Self(Mutex::new(Held::Refused(
            "a picture can only come from a command that the model runs itself, and not in a job"
                .to_owned(),
        )))
    }
}

impl Pictures {
    fn set(&self, held: Held) -> Held {
        std::mem::replace(
            &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner),
            held,
        )
    }

    /// Take pictures from here on, or say why `refused`.
    pub(crate) fn open(&self, refused: Option<String>) {
        self.set(refused.map_or_else(|| Held::Taken(Vec::new()), Held::Refused));
    }

    /// Forget those of a run that is done once more.
    pub(crate) fn run_again(&self) {
        if let Held::Taken(taken) = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            taken.clear();
        }
    }

    /// Hand out what came, in its order. The call is over, so no more are taken.
    pub(crate) fn finish(&self) -> Vec<Attachment> {
        match self.set(Held::Refused("the command's call has ended".to_owned())) {
            Held::Taken(taken) => taken,
            Held::Refused(_) => Vec::new(),
        }
    }
}

impl PictureHost for Pictures {
    fn picture(&self, picture: Attachment) -> Result<()> {
        picture
            .kind()
            .ok()
            .filter(|kind| part(*kind) == Part::Image)
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "{} is not a PNG, JPEG, GIF, or WebP picture",
                    picture.name()
                ))
            })?;
        match &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            Held::Refused(why) => Err(Error::Invalid(why.clone())),
            Held::Taken(taken) if taken.len() >= MOST => Err(Error::Invalid(format!(
                "one bash call can return at most {MOST} pictures; take the next one in another call"
            ))),
            Held::Taken(taken) => {
                taken.push(picture);
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests;
