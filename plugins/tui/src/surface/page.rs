//! A page a command has up: what it is told, and what the person does on it.

use std::any::Any;
use std::sync::Mutex;

use async_trait::async_trait;
use futures::future::OptionFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt as _, StreamExt as _};
use servo_agent_plugin_sdk::{OpenPage, Page, PageAct, PageAnswer, PageContent, PageQuestion};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{AbortHandle, JoinError, spawn_blocking};

use super::{Board, Down};
use crate::app::modal::{PageId, Reading, Shown};
use crate::browser::{Ask, Browser, Got, Read};
use crate::clipboard;
use crate::pager::Pager;
use crate::seen;

/// What a command's own code ended in where the page asked it something.
type Panic = Box<dyn Any + Send>;

/// `page` as it is put up, and what comes of the keys there.
pub(super) fn shown(
    id: PageId,
    page: Page,
    height: u16,
    tint: bool,
) -> (Shown, mpsc::UnboundedReceiver<Reading>) {
    let (heard, readings) = mpsc::unbounded_channel();
    let mut pager = Box::new(Pager::new(page, height));
    if let Some(browser) = pager.browser_mut() {
        browser.set_tint(tint);
    }
    let asks = pager.wants();
    let sheets = pager.browser().map(Browser::sheets);
    let _ = heard.send(Reading::Asked(sheets, asks));
    (Shown::Page { id, pager, heard }, readings)
}

/// Answer what the page asks for until it is gone. Says whether the person closed it.
///
/// What they do on it goes to `acts`, where a command hears it.
pub(super) async fn attend(
    board: Board,
    id: PageId,
    mut readings: mpsc::UnboundedReceiver<Reading>,
    acts: Option<mpsc::UnboundedSender<PageAct>>,
) -> Result<bool, Panic> {
    // The detail of the row opened last. One that was left is nothing to wait for.
    let mut reading = OptionFuture::default();
    let mut asked = FuturesUnordered::new();
    let mut copying = OptionFuture::default();
    // What reaches out of the terminal: the clipboard and the browser.
    let mut hands = FuturesUnordered::new();
    loop {
        tokio::select! {
            key = readings.recv() => match key {
                Some(Reading::Opened(row, detail)) => {
                    let read = move || (row, detail.text().into_owned());
                    reading = Some(spawn_blocking(read)).into();
                }
                Some(Reading::Asked(sheets, asks)) => for ask in asks {
                    match ask {
                        Ask::Copy(code) => {
                            hands.push(async move { Some(Got::Copied(hands::copy(&code).await)) }.boxed());
                            continue;
                        }
                        Ask::Open(url) => {
                            hands.push(async move { hands::open(&url).await.err().map(Got::Unopened) }.boxed());
                            continue;
                        }
                        Ask::Picture(path) => {
                            hands.push(async move { hands::open_picture(&path).await.err().map(Got::Unopened) }.boxed());
                            continue;
                        }
                        Ask::Sheet(..) | Ask::Find(_) | Ask::Preview(..) => {}
                    }
                    let sheets = sheets.clone();
                    asked.push(spawn_blocking(move || {
                        let got = match (ask, &sheets) {
                            (Ask::Sheet(row, sheet), Some(sheets)) => {
                                Got::Sheet(row, sheet, Read::of(sheets.read(row, sheet)))
                            }
                            (Ask::Find(text), Some(sheets)) => {
                                let rows = sheets.find(&text);
                                Got::Found(text, rows)
                            }
                            (Ask::Preview(preview, text), _) => {
                                let says = Read::of(preview.read(&text));
                                Got::Previewed(text, says)
                            }
                            (Ask::Sheet(..) | Ask::Find(_), None)
                            | (Ask::Copy(_) | Ask::Open(_) | Ask::Picture(_), _) => {
                                return None;
                            }
                        };
                        Some((sheets, got))
                    }));
                },
                Some(Reading::Acted(act)) => {
                    if let Some(acts) = &acts {
                        let _ = acts.send(act);
                    }
                }
                Some(Reading::Copied(text)) => {
                    let copy = async move { (text.lines().count(), clipboard::copy(&text).await) };
                    copying = Some(Box::pin(copy)).into();
                }
                Some(Reading::Closed) => return Ok(true),
                None => return Ok(false),
            },
            Some(got) = asked.next() => {
                match got.map_err(JoinError::try_into_panic) {
                    Ok(Some((sheets, got))) => board.app().page_got(id, sheets.as_ref(), got),
                    Ok(None) => {}
                    Err(Ok(panic)) => return Err(panic),
                    Err(Err(_)) => return Ok(false),
                }
                board.ask_for_frame();
            }
            Some(got) = hands.next() => {
                if let Some(got) = got {
                    board.app().page_got(id, None, got);
                    board.ask_for_frame();
                }
            }
            Some((lines, copied)) = &mut copying => {
                copying = OptionFuture::default();
                say(&board, id, match copied {
                    Ok(_) if lines == 1 => "Copied 1 line".to_owned(),
                    Ok(_) => format!("Copied {lines} lines"),
                    Err(why) => format!("Could not copy: {why}"),
                });
            }
            Some(read) = &mut reading => {
                reading = OptionFuture::default();
                match read.map_err(JoinError::try_into_panic) {
                    Ok((row, text)) => {
                        board.app().with_page(id, |pager| pager.read(row, &text));
                    }
                    Err(Ok(panic)) => return Err(panic),
                    Err(Err(_)) => return Ok(false),
                }
                board.ask_for_frame();
            }
        }
    }
}

/// Whether anything can be done on `page`, beyond looking at it.
pub(super) fn has_actions(page: &Page) -> bool {
    match &page.content {
        PageContent::Browser { browser, .. } => {
            !browser.actions.is_empty() || browser.rows.iter().any(|row| !row.actions.is_empty())
        }
        PageContent::Diagram(diagram) => {
            let boxes = &diagram.boxes;
            !diagram.actions.is_empty() || boxes.iter().any(|each| !each.actions.is_empty())
        }
        PageContent::Review(_) => true,
        _ => false,
    }
}

fn say(board: &Board, id: PageId, text: String) {
    board.app().with_page(id, |pager| {
        pager.tell(text);
    });
    board.ask_for_frame();
}

/// A page that is up while its command goes on.
pub(super) struct Up {
    board: Board,
    id: PageId,
    height: u16,
    /// What the person does, and how much of it the command has taken.
    acts: tokio::sync::Mutex<(mpsc::UnboundedReceiver<PageAct>, usize)>,
    /// What the command's own code ended in, which ends the command once it asks.
    panicked: Mutex<oneshot::Receiver<Panic>>,
    attends: AbortHandle,
}

impl Up {
    pub(super) fn open(board: Board, page: Page, height: u16) -> Self {
        let id = PageId::next();
        let tint = board.app().diff_tint;
        let (shown, readings) = shown(id, page, height, tint);
        let (tell, acts) = mpsc::unbounded_channel();
        let (fails, panicked) = oneshot::channel();
        let attending = attend(board.clone(), id, readings, Some(tell.clone()));
        board.app().show_modal(shown);
        board.ask_for_frame();
        let attends = tokio::spawn(async move {
            if let Err(panic) = attending.await {
                let _ = fails.send(panic);
            }
            // Only now does the command hear that there is nothing more to come.
            drop(tell);
        });
        Self {
            board,
            id,
            height,
            acts: tokio::sync::Mutex::new((acts, 0)),
            panicked: Mutex::new(panicked),
            attends: attends.abort_handle(),
        }
    }
}

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        let mut acts = self.acts.lock().await;
        let (acts, taken) = &mut *acts;
        // One that came for a wait that was dropped is still to be done.
        self.board
            .app()
            .with_page(self.id, |pager| pager.ready(*taken));
        self.board.ask_for_frame();
        let act = acts.recv().await;
        if act.is_some() {
            *taken += 1;
        } else {
            let panicked = self
                .panicked
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .try_recv();
            if let Ok(panic) = panicked {
                std::panic::resume_unwind(panic);
            }
        }
        act
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        seen::asked();
        if let Some(field) = question.field.as_ref().filter(|field| field.lines) {
            return match self.board.edited(field.text.clone()).await {
                Ok(text) => Some(PageAnswer::Typed(text)),
                Err(why) => {
                    self.say(&why);
                    None
                }
            };
        }
        // Dropped after `answered`, which is how it knows that nobody waits.
        let _down = Down(&self.board);
        let (answer, answered) = oneshot::channel();
        self.board
            .app()
            .with_page(self.id, |pager| pager.ask(question, answer));
        self.board.ask_for_frame();
        answered.await.ok()
    }

    fn show(&self, page: Page) {
        self.board
            .app()
            .with_page(self.id, |pager| pager.show(page, self.height));
        self.board.ask_for_frame();
    }

    fn say(&self, text: &str) {
        say(&self.board, self.id, text.to_owned());
    }
}

impl Drop for Up {
    fn drop(&mut self) {
        self.attends.abort();
        self.board.app().close_page(self.id);
        self.board.ask_for_frame();
    }
}

#[cfg(not(test))]
mod hands {
    pub(super) use crate::clipboard::copy;
    pub(super) use crate::opener::{open, open_picture};
}

/// A test leaves the clipboard and the browser of the machine alone.
#[cfg(test)]
mod hands {
    use crate::clipboard::Copied;

    pub(super) async fn copy(_: &str) -> Result<Copied, String> {
        Ok(Copied::Tool("a test"))
    }

    pub(super) async fn open(_: &str) -> Result<(), String> {
        Err("a test opens nothing".to_owned())
    }

    pub(super) async fn open_picture(_: &std::path::Path) -> Result<(), String> {
        Err("a test opens nothing".to_owned())
    }
}
