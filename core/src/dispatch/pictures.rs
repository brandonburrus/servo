//! The pictures that the commands of one `bash` call hand to the model and show the user.

use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Attachment, AttachmentKind, Error, Picture, PictureHost, PictureToShow, PicturesForUser,
    Result, ShownPicture,
};

mod fit;
pub(crate) use fit::LARGEST;

/// The most pictures one call may hand over, and the most that it may show the user.
pub(crate) const MOST: usize = 4;

/// The most that one call may try. One that fails can take as long as one that is shown.
const MOST_TRIED: usize = 4 * MOST;

/// Holds what the commands of a call hand over until the call is done.
#[derive(Debug)]
pub(crate) struct Pictures {
    held: Mutex<Held<Attachment>>,
    /// What the user is shown.
    shown: Mutex<Held<ToUser>>,
    /// Kept while a picture is made to fit, so that the commands of a call come one after
    /// the other and none is decoded that has no place.
    turn: tokio::sync::Mutex<()>,
}

/// What one command shows the user, side by side.
#[derive(Debug)]
pub(crate) struct ToUser {
    pub(crate) pictures: Vec<OneToUser>,
    /// They can be laid over each other.
    pub(crate) compare: bool,
}

/// One picture for the user: its file as it was, and its width and height.
#[derive(Debug)]
pub(crate) struct OneToUser {
    pub(crate) picture: PictureToShow,
    pub(crate) media_type: &'static str,
    pub(crate) size: (u32, u32),
}

/// How many pictures something has.
trait Counted {
    fn count(&self) -> usize;
}

impl Counted for Attachment {
    fn count(&self) -> usize {
        1
    }
}

impl Counted for ToUser {
    fn count(&self) -> usize {
        self.pictures.len()
    }
}

#[derive(Debug)]
enum Held<T> {
    /// None is taken, and why.
    Refused(String),
    Taken(Taken<T>),
}

#[derive(Debug)]
struct Taken<T> {
    files: Vec<T>,
    /// How many were tried, those that could not be shown included.
    tried: usize,
}

impl<T> Default for Taken<T> {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            tried: 0,
        }
    }
}

impl<T: Counted> Held<T> {
    fn new(refused: Option<String>) -> Self {
        refused.map_or_else(|| Self::Taken(Taken::default()), Self::Refused)
    }

    /// Why no other is taken. `full` says it when there are enough.
    fn refusal(&self, full: impl FnOnce() -> String) -> Option<String> {
        match self {
            Self::Refused(why) => Some(why.clone()),
            Self::Taken(taken) => {
                let count: usize = taken.files.iter().map(T::count).sum();
                (count >= MOST || taken.tried >= MOST_TRIED).then(full)
            }
        }
    }

    fn run_again(&mut self) {
        if let Self::Taken(taken) = self {
            *taken = Taken::default();
        }
    }

    fn finish(&mut self) -> Vec<T> {
        let ended = Self::Refused("the command's call has ended".to_owned());
        match std::mem::replace(self, ended) {
            Self::Taken(taken) => taken.files,
            Self::Refused(_) => Vec::new(),
        }
    }
}

fn enough_seen() -> String {
    format!("one bash call can return at most {MOST} pictures; take the next one in another call")
}

fn enough_shown() -> String {
    format!("one call can show {MOST} pictures; show the others in another call")
}

/// Whether two pictures have the same proportions, but for what rounding a side to whole
/// pixels makes of them.
fn is_alike((width, height): (u32, u32), (other_width, other_height): (u32, u32)) -> bool {
    let one = u64::from(width) * u64::from(other_height);
    let other = u64::from(other_width) * u64::from(height);
    one.abs_diff(other) <= u64::from(width.max(other_width).max(height).max(other_height))
}

impl Default for Pictures {
    fn default() -> Self {
        let refused =
            "a picture can only come from a command that the model runs itself, and not in a job";
        Self {
            held: Mutex::new(Held::Refused(refused.to_owned())),
            shown: Mutex::new(Held::Refused(refused.to_owned())),
            turn: tokio::sync::Mutex::default(),
        }
    }
}

fn locked<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pictures {
    /// Take pictures from here on, for the model unless `unseen` says why not, and for the
    /// user unless `unshown` does.
    pub(crate) fn open(&self, unseen: Option<String>, unshown: Option<String>) {
        *locked(&self.held) = Held::new(unseen);
        *locked(&self.shown) = Held::new(unshown);
    }

    /// Forget those of a run that is done once more.
    pub(crate) fn run_again(&self) {
        locked(&self.held).run_again();
        locked(&self.shown).run_again();
    }

    /// Hand out what came for the model and for the user, in its order. The call is over, so
    /// no more are taken.
    pub(crate) fn finish(&self) -> (Vec<Attachment>, Vec<ToUser>) {
        (locked(&self.held).finish(), locked(&self.shown).finish())
    }

    /// The pictures for the model so far, when there is room for one more.
    fn with_room<T>(&self, then: impl FnOnce(&mut Taken<Attachment>) -> T) -> Result<T> {
        let mut held = locked(&self.held);
        let refusal = held.refusal(enough_seen);
        match (&mut *held, refusal) {
            (Held::Taken(taken), None) => Ok(then(taken)),
            (_, why) => Err(Error::Invalid(why.unwrap_or_default())),
        }
    }

    /// Count one more that is tried for the user, which `held` others come with.
    fn tries(&self, held: usize) -> Result<()> {
        let mut shown = locked(&self.shown);
        if let Some(why) = shown.refusal(enough_shown) {
            return Err(Error::Invalid(why));
        }
        if let Held::Taken(taken) = &mut *shown {
            let count: usize = taken.files.iter().map(Counted::count).sum();
            if count + held >= MOST {
                return Err(Error::Invalid(enough_shown()));
            }
            taken.tried += 1;
        }
        Ok(())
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
        locked(&self.held).refusal(enough_seen)
    }

    async fn pictures(&self, pictures: Vec<Picture>) -> Vec<Result<ShownPicture>> {
        let mut shown = Vec::with_capacity(pictures.len());
        for picture in pictures {
            shown.push(self.take(picture).await);
        }
        shown
    }

    fn show_refusal(&self) -> Option<String> {
        locked(&self.shown).refusal(enough_shown)
    }

    async fn show(&self, pictures: Vec<PictureToShow>, compare: bool) -> PicturesForUser {
        let _turn = self.turn.lock().await;
        let mut told = Vec::with_capacity(pictures.len());
        let mut taken: Vec<OneToUser> = Vec::new();
        for picture in pictures {
            let one = match self.tries(taken.len()) {
                Ok(()) => looked_through(picture).await,
                Err(error) => Err(error),
            };
            told.push(one.map(|one| {
                let size = one.size;
                taken.push(one);
                size
            }));
        }
        let compare = compare
            && matches!(&taken[..], [one, other] if told.len() == 2 && is_alike(one.size, other.size));
        if !taken.is_empty() {
            match &mut *locked(&self.shown) {
                Held::Taken(all) => all.files.push(ToUser {
                    pictures: taken,
                    compare,
                }),
                // The call ended on the way.
                Held::Refused(why) => {
                    let ended = |_| Err(Error::Invalid(why.clone()));
                    return PicturesForUser::new(told.iter().map(ended).collect(), false);
                }
            }
        }
        PicturesForUser::new(told, compare)
    }
}

/// Look through all of a picture for the user, so that nobody is shown a broken one.
async fn looked_through(mut picture: PictureToShow) -> Result<OneToUser> {
    let media_type = AttachmentKind::sniff(&picture.bytes).map_or("", |it| it.media_type());
    let (size, bytes) = fit::measured(std::mem::take(&mut picture.bytes)).await?;
    picture.bytes = bytes;
    Ok(OneToUser {
        picture,
        media_type,
        size,
    })
}

#[cfg(test)]
mod tests;
