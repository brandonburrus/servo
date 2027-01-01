//! The pictures that the commands of one `bash` call hand to the model.

use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{Attachment, Error, Picture, PictureHost, Result, ShownPicture};

mod fit;
pub(crate) use fit::LARGEST;

/// The most pictures one call may hand over.
pub(crate) const MOST: usize = 4;

/// The most that one call may try. One that fails can take as long as one that is shown.
const MOST_TRIED: usize = 4 * MOST;

/// Holds what the commands of a call hand over until the call is done.
#[derive(Debug)]
pub(crate) struct Pictures {
    held: Mutex<Held>,
    /// Kept while a picture is made to fit, so that the commands of a call come one after
    /// the other and none is decoded that has no place.
    turn: tokio::sync::Mutex<()>,
}

#[derive(Debug)]
enum Held {
    /// None is taken, and why.
    Refused(String),
    Taken(Taken),
}

#[derive(Debug, Default)]
struct Taken {
    files: Vec<Attachment>,
    /// How many were tried, those that could not be shown included.
    tried: usize,
}

impl Held {
    /// Why no other is taken.
    fn refusal(&self) -> Option<String> {
        match self {
            Self::Refused(why) => Some(why.clone()),
            Self::Taken(taken) if taken.files.len() >= MOST || taken.tried >= MOST_TRIED => {
                Some(format!(
                    "one bash call can return at most {MOST} pictures; take the next one in \
                     another call"
                ))
            }
            Self::Taken(_) => None,
        }
    }
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            held: Mutex::new(Held::Refused(
                "a picture can only come from a command that the model runs itself, and not in a job"
                    .to_owned(),
            )),
            turn: tokio::sync::Mutex::default(),
        }
    }
}

impl Pictures {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take pictures from here on, or say why `refused`.
    pub(crate) fn open(&self, refused: Option<String>) {
        *self.held() = refused.map_or_else(|| Held::Taken(Taken::default()), Held::Refused);
    }

    /// Forget those of a run that is done once more.
    pub(crate) fn run_again(&self) {
        if let Held::Taken(taken) = &mut *self.held() {
            *taken = Taken::default();
        }
    }

    /// Hand out what came, in its order. The call is over, so no more are taken.
    pub(crate) fn finish(&self) -> Vec<Attachment> {
        let ended = Held::Refused("the command's call has ended".to_owned());
        match std::mem::replace(&mut *self.held(), ended) {
            Held::Taken(taken) => taken.files,
            Held::Refused(_) => Vec::new(),
        }
    }

    /// The pictures so far, when there is room for one more.
    fn with_room<T>(&self, then: impl FnOnce(&mut Taken) -> T) -> Result<T> {
        let mut held = self.held();
        let refusal = held.refusal();
        match (&mut *held, refusal) {
            (Held::Taken(taken), None) => Ok(then(taken)),
            (_, why) => Err(Error::Invalid(why.unwrap_or_default())),
        }
    }

    async fn take(&self, picture: Picture) -> Result<ShownPicture> {
        let _turn = self.turn.lock().await;
        self.with_room(|_| ())?;
        let fitted = fit::fit(picture).await;
        let fitted = self.with_room(|taken| {
            taken.tried += 1;
            fitted.map(|fitted| {
                taken.files.push(fitted.file);
                (taken.files.len(), fitted.size, fitted.shown, fitted.region)
            })
        })?;
        let (number, size, shown, region) = fitted?;
        Ok(ShownPicture::new(number, size, shown).with_region(region))
    }
}

#[async_trait]
impl PictureHost for Pictures {
    fn refusal(&self) -> Option<String> {
        self.held().refusal()
    }

    async fn pictures(&self, pictures: Vec<Picture>) -> Vec<Result<ShownPicture>> {
        let mut shown = Vec::with_capacity(pictures.len());
        for picture in pictures {
            shown.push(self.take(picture).await);
        }
        shown
    }
}

#[cfg(test)]
mod tests;
