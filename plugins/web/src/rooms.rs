//! The connections there are: those at the door, and the pages that are in.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio_util::sync::CancellationToken;

/// How many can be at the door at once.
const DOOR_MOST: usize = 20;
/// How many pages can be open.
const PAGES_MOST: usize = 32;

#[derive(Debug, Default)]
struct All {
    last: u64,
    door: BTreeMap<u64, CancellationToken>,
    pages: BTreeMap<u64, (String, CancellationToken)>,
}

#[derive(Debug, Default)]
pub(crate) struct Rooms(Mutex<All>);

/// The place of one connection, which it has until this is dropped.
#[derive(Debug)]
pub(crate) struct Room {
    rooms: Arc<Rooms>,
    pub(crate) number: u64,
    /// Told when the connection has to end.
    pub(crate) ends: CancellationToken,
}

impl Rooms {
    /// Take a place at the door, from the one that stood there longest when it is full. So
    /// nobody keeps the owner out by standing there.
    pub(crate) fn wait(self: &Arc<Self>) -> Room {
        let mut all = self.all();
        if all.door.len() >= DOOR_MOST
            && let Some((_, oldest)) = all.door.pop_first()
        {
            oldest.cancel();
        }
        all.last += 1;
        let (number, ends) = (all.last, CancellationToken::new());
        all.door.insert(number, ends.clone());
        Room {
            rooms: Arc::clone(self),
            number,
            ends,
        }
    }

    /// Put a page back at the door, where it is nobody's and can still be told why it goes.
    pub(crate) fn show_out(&self, number: u64) {
        let mut all = self.all();
        if let Some((_, ends)) = all.pages.remove(&number) {
            all.door.insert(number, ends);
        }
    }

    /// End every page of these browsers.
    pub(crate) fn end(&self, browsers: &BTreeSet<String>) {
        for (browser, ends) in self.all().pages.values() {
            if browsers.contains(browser) {
                ends.cancel();
            }
        }
    }

    pub(crate) fn end_all(&self) {
        let all = self.all();
        all.door.values().for_each(CancellationToken::cancel);
        all.pages.values().for_each(|(_, ends)| ends.cancel());
    }

    /// The browsers that have a page open.
    pub(crate) fn there(&self) -> BTreeSet<String> {
        self.all()
            .pages
            .values()
            .map(|(browser, _)| browser.clone())
            .collect()
    }

    fn all(&self) -> MutexGuard<'_, All> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Room {
    /// Come in as `browser`, if there is room.
    pub(crate) fn enter(&self, browser: &str) -> bool {
        let mut all = self.rooms.all();
        all.door.remove(&self.number);
        if all.pages.len() >= PAGES_MOST {
            return false;
        }
        all.pages
            .insert(self.number, (browser.to_owned(), self.ends.clone()));
        true
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let mut all = self.rooms.all();
        all.door.remove(&self.number);
        all.pages.remove(&self.number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_door_makes_room_for_who_comes_last() {
        let rooms = Arc::new(Rooms::default());
        let mut waiting: Vec<Room> = (0..DOOR_MOST).map(|_| rooms.wait()).collect();
        assert!(waiting.iter().all(|it| !it.ends.is_cancelled()));
        waiting.push(rooms.wait());
        let ended: Vec<bool> = waiting.iter().map(|it| it.ends.is_cancelled()).collect();
        assert_eq!(ended.iter().filter(|it| **it).count(), 1);
        assert!(ended[0]);
    }

    #[test]
    fn pages_have_an_end_and_leave_their_place() {
        let rooms = Arc::new(Rooms::default());
        let pages: Vec<Room> = (0..PAGES_MOST).map(|_| rooms.wait()).collect();
        assert!(pages.iter().all(|it| it.enter("b")));
        let more = rooms.wait();
        assert!(!more.enter("b"));
        drop(pages);
        assert!(rooms.there().is_empty());
        assert!(rooms.wait().enter("b"));
    }

    #[test]
    fn a_browser_that_is_forgotten_loses_its_pages() {
        let rooms = Arc::new(Rooms::default());
        let (one, other) = (rooms.wait(), rooms.wait());
        assert!(one.enter("a") && other.enter("b"));
        rooms.end(&BTreeSet::from(["a".to_owned()]));
        assert!(one.ends.is_cancelled() && !other.ends.is_cancelled());
        let shown_out = rooms.wait();
        assert!(shown_out.enter("a"));
        rooms.show_out(shown_out.number);
        rooms.end(&BTreeSet::from(["a".to_owned()]));
        assert!(!shown_out.ends.is_cancelled());
        rooms.end_all();
        assert!(shown_out.ends.is_cancelled());
        assert!(other.ends.is_cancelled());
    }
}
