//! What a person can do on a page, beyond looking at it.
//!
//! A command shows a page with
//! [`FrontendServices::open_page`](crate::FrontendServices::open_page) and goes on running
//! while it is up. The page names what can be done on it as [`PageAction`]s, the surface
//! teaches their keys, and the command hears which one was taken through [`OpenPage`]. It
//! can ask something on the page, and show it anew when what it is about has changed.
//!
//! What keys move, open, and go back belongs to the surface. Everything here is plain data
//! but for a [`PagePreview`], so a surface in another process does the same.

use crate::protocol::{PageAct, PageAnswer, PageQuestion};
use std::fmt;

use async_trait::async_trait;

use crate::protocol::Page;

/// A page that is up, for the command that shows it.
///
/// Dropping it closes the page. A second page opens on top of the first, which is there
/// again once the second is closed.
#[async_trait]
pub trait OpenPage: Send + Sync {
    /// The next thing the person does, or `None` once they have closed the page.
    ///
    /// The page takes no other action until this is called again, so that one that takes
    /// a while is not done twice. Nothing is lost when the future is dropped before it is
    /// done, so it can be raced with what the page is about.
    async fn next(&self) -> Option<PageAct>;

    /// Ask something on the page. `None` when the person went back, or closed the page.
    ///
    /// Asking again takes the place of a question that is still up.
    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer>;

    /// Show `page` in place of what is up.
    ///
    /// The person stays on the row they were on, by [`BrowserRow::id`], wherever it is
    /// now, unless [`Browser::start`] names another than the first.
    ///
    /// [`BrowserRow::id`]: crate::BrowserRow::id
    /// [`Browser::start`]: crate::Browser::start
    fn show(&self, page: Page);

    /// Say `text` on the page, on one line, until the next key.
    fn say(&self, text: &str);
}

impl fmt::Debug for dyn OpenPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenPage").finish_non_exhaustive()
    }
}
