//! The pictures that the commands of one `bash` call hand to the model.

use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use servo_agent_sdk::{Attachment, Error, Picture, PictureHost, Result, ShownPicture};

mod fit;
pub(crate) use fit::LARGEST;

/// The most pictures one call may hand over.
pub(crate) const MOST: usize = 4;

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
    Taken(Vec<Attachment>),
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
        *self.held() = refused.map_or_else(|| Held::Taken(Vec::new()), Held::Refused);
    }

    /// Forget those of a run that is done once more.
    pub(crate) fn run_again(&self) {
        if let Held::Taken(taken) = &mut *self.held() {
            taken.clear();
        }
    }

    /// Hand out what came, in its order. The call is over, so no more are taken.
    pub(crate) fn finish(&self) -> Vec<Attachment> {
        let ended = Held::Refused("the command's call has ended".to_owned());
        match std::mem::replace(&mut *self.held(), ended) {
            Held::Taken(taken) => taken,
            Held::Refused(_) => Vec::new(),
        }
    }

    /// The pictures so far, when there is room for one more.
    fn with_room<T>(&self, then: impl FnOnce(&mut Vec<Attachment>) -> T) -> Result<T> {
        match &mut *self.held() {
            Held::Refused(why) => Err(Error::Invalid(why.clone())),
            Held::Taken(taken) if taken.len() >= MOST => Err(Error::Invalid(format!(
                "one bash call can return at most {MOST} pictures; take the next one in another call"
            ))),
            Held::Taken(taken) => Ok(then(taken)),
        }
    }

    async fn take(&self, picture: Picture) -> Result<ShownPicture> {
        let _turn = self.turn.lock().await;
        self.with_room(|_| ())?;
        let fitted = fit::fit(picture).await?;
        let number = self.with_room(|taken| {
            taken.push(fitted.file);
            taken.len()
        })?;
        Ok(ShownPicture::new(number, fitted.size, fitted.shown).with_region(fitted.region))
    }
}

#[async_trait]
impl PictureHost for Pictures {
    fn refusal(&self) -> Option<String> {
        match &*self.held() {
            Held::Refused(why) => Some(why.clone()),
            Held::Taken(_) => None,
        }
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
