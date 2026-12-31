//! The connections there are: those at the door, those of a known browser that still has to give
//! the password, and the pages that are in.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use tokio_util::sync::CancellationToken;

use crate::browsers::AWAY;

/// How many can be at the door at once.
const DOOR_MOST: usize = 20;
/// How many of known browsers can be on their way in at once.
const KNOWN_MOST: usize = 20;
/// How many pages can be open.
const PAGES_MOST: usize = 32;
/// A page that was not known to be there for this long was not, although its connection held: the
/// computer slept. The connection of a page on the same computer goes on as if nothing was.
const SLEPT: Duration = Duration::from_secs(AWAY);

#[derive(Debug, Default)]
struct All {
    last: u64,
    door: BTreeMap<u64, CancellationToken>,
    /// Those that are known, by the ID of their browser, and are not in.
    known: BTreeMap<u64, (String, CancellationToken)>,
    pages: BTreeMap<u64, (String, CancellationToken)>,
    /// When each page that is asked for it was last known to be there, by the clock on the wall,
    /// which goes on while the computer sleeps.
    awake: BTreeMap<u64, SystemTime>,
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

    /// Put one that is known back at the door, where it is nobody's and can still be told why it
    /// goes.
    pub(crate) fn show_out(&self, number: u64) {
        let mut all = self.all();
        if let Some((_, ends)) = all.known.remove(&number) {
            all.door.insert(number, ends);
        }
    }

    /// End every connection of the browsers that `goes` is true for, in or not.
    pub(crate) fn end(&self, goes: impl Fn(&str) -> bool) {
        let all = self.all();
        for (browser, ends) in all.known.values().chain(all.pages.values()) {
            if goes(browser) {
                ends.cancel();
            }
        }
    }

    pub(crate) fn end_all(&self) {
        let all = self.all();
        all.door.values().for_each(CancellationToken::cancel);
        let known = all.known.values().chain(all.pages.values());
        known.for_each(|(_, ends)| ends.cancel());
    }

    /// End those that are known and not in, as what they were asked for has changed.
    pub(crate) fn end_known(&self) {
        let all = self.all();
        all.known.values().for_each(|(_, ends)| ends.cancel());
    }

    /// The browsers that have a page open. One that was not let in yet has none, and a page that
    /// was ended or that slept is gone, also before it noticed.
    pub(crate) fn there(&self) -> BTreeSet<String> {
        let all = self.all();
        all.awake
            .iter()
            .filter(|(_, last)| !has_slept(**last))
            .filter_map(|(number, _)| all.pages.get(number))
            .filter(|(_, ends)| !ends.is_cancelled())
            .map(|(browser, _)| browser.clone())
            .collect()
    }

    /// Have the pages that are there be last seen at `then`.
    #[cfg(test)]
    pub(crate) fn pretend(&self, then: SystemTime) {
        self.all().awake.values_mut().for_each(|it| *it = then);
    }

    fn all(&self) -> MutexGuard<'_, All> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Room {
    /// Be known as `browser` from now on, so that whatever ends that one's pages ends this too.
    /// As at the door, the one that waited longest makes room.
    pub(crate) fn is_of(&self, browser: &str) {
        let mut all = self.rooms.all();
        all.door.remove(&self.number);
        if all.known.len() >= KNOWN_MOST
            && let Some((_, (_, oldest))) = all.known.pop_first()
        {
            oldest.cancel();
        }
        all.known
            .insert(self.number, (browser.to_owned(), self.ends.clone()));
    }

    /// Come in as the browser that it is known as, if there is room for one more page and nothing
    /// ended it meanwhile.
    pub(crate) fn enter(&self) -> bool {
        let mut all = self.rooms.all();
        let Some(known) = all.known.remove(&self.number) else {
            return false;
        };
        if known.1.is_cancelled() || all.pages.len() >= PAGES_MOST {
            return false;
        }
        all.pages.insert(self.number, known);
        true
    }

    /// Say that this page is there now. It answers whether it was all the time since it last did,
    /// and once it was not it stays gone.
    pub(crate) fn is_awake(&self) -> bool {
        let mut all = self.rooms.all();
        let now = SystemTime::now();
        let last = all.awake.entry(self.number).or_insert(now);
        if has_slept(*last) {
            return false;
        }
        *last = now;
        true
    }

    /// When it was last known to be there: now, or before the computer slept. It is nothing for a
    /// connection that never said so.
    pub(crate) fn last(&self) -> Option<SystemTime> {
        self.rooms.all().awake.get(&self.number)?;
        self.is_awake();
        self.rooms.all().awake.get(&self.number).copied()
    }
}

fn has_slept(last: SystemTime) -> bool {
    last.elapsed().is_ok_and(|it| it >= SLEPT)
}

impl Drop for Room {
    fn drop(&mut self) {
        let mut all = self.rooms.all();
        all.door.remove(&self.number);
        all.known.remove(&self.number);
        all.pages.remove(&self.number);
        all.awake.remove(&self.number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comes_in(room: &Room, browser: &str) -> bool {
        room.is_of(browser);
        room.enter() && room.is_awake()
    }

    #[test]
    fn a_browser_is_there_once_it_is_in_and_not_while_it_is_only_known() {
        let rooms = Arc::new(Rooms::default());
        let room = rooms.wait();
        assert!(!room.enter(), "nobody knows it yet");
        room.is_of("a");
        assert!(rooms.there().is_empty());
        assert!(room.enter());
        assert!(rooms.there().is_empty(), "it says so itself");
        assert_eq!(room.last(), None);
        assert!(room.is_awake());
        assert_eq!(rooms.there(), BTreeSet::from(["a".to_owned()]));

        // Those that wait for a password take no page, and make room for each other.
        let waiting: Vec<Room> = (0..=KNOWN_MOST).map(|_| rooms.wait()).collect();
        waiting.iter().for_each(|it| it.is_of("b"));
        let ended = waiting.iter().filter(|it| it.ends.is_cancelled()).count();
        assert_eq!((ended, waiting[0].ends.is_cancelled()), (1, true));
        assert!(!waiting[0].enter());
        rooms.end(|it| it == "b");
        assert!(waiting.iter().all(|it| it.ends.is_cancelled()));
        assert!(!room.ends.is_cancelled());
    }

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
        let pages: Vec<Room> = (0..PAGES_MOST)
            .map(|_| {
                let room = rooms.wait();
                assert!(comes_in(&room, "b"));
                room
            })
            .collect();
        let more = rooms.wait();
        assert!(!comes_in(&more, "b"));
        drop(pages);
        assert!(rooms.there().is_empty());
        assert!(comes_in(&rooms.wait(), "b"));
    }

    #[test]
    fn a_page_was_there_until_the_computer_slept() {
        let rooms = Arc::new(Rooms::default());
        let (one, other) = (rooms.wait(), rooms.wait());
        assert!(comes_in(&one, "a") && comes_in(&other, "b"));
        assert!(one.last().expect("it is in").elapsed().expect("past") < SLEPT);
        let before = SystemTime::now() - SLEPT * 2;
        rooms.pretend(before);
        // Nobody waits for the page to notice.
        assert!(rooms.there().is_empty());
        assert!(!one.is_awake() && !one.is_awake());
        assert_eq!(one.last(), Some(before));
    }

    #[test]
    fn what_was_asked_of_those_that_wait_can_end() {
        let rooms = Arc::new(Rooms::default());
        let (page, waits) = (rooms.wait(), rooms.wait());
        assert!(comes_in(&page, "a"));
        waits.is_of("a");
        rooms.end_known();
        assert!(waits.ends.is_cancelled() && !page.ends.is_cancelled());
        assert!(!waits.enter(), "also when it was just let in");
    }

    #[test]
    fn a_browser_that_is_forgotten_loses_its_pages() {
        let rooms = Arc::new(Rooms::default());
        let (one, other) = (rooms.wait(), rooms.wait());
        assert!(comes_in(&one, "a") && comes_in(&other, "b"));
        rooms.end(|it| it == "a");
        assert!(one.ends.is_cancelled() && !other.ends.is_cancelled());
        let shown_out = rooms.wait();
        shown_out.is_of("a");
        rooms.show_out(shown_out.number);
        rooms.end(|it| it == "a");
        assert!(!shown_out.ends.is_cancelled());
        rooms.end_all();
        assert!(shown_out.ends.is_cancelled());
        assert!(other.ends.is_cancelled());
    }
}
