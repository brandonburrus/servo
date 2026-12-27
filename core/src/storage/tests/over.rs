use std::cell::RefCell;

use super::deleting::listed;
use super::*;

/// A host for which `holding` have work, and which cannot remove the files of `stuck`.
#[derive(Default)]
struct Host<'a> {
    holding: Vec<SessionId>,
    stuck: Vec<SessionId>,
    /// What happens elsewhere while the host looks at a session.
    meanwhile: Option<&'a dyn Fn(&SessionId)>,
    asked: RefCell<Vec<SessionId>>,
}

impl Deletes for Host<'_> {
    fn plan(&self, contents: Contents) -> Plan {
        let id = contents.sessions[0].clone();
        self.asked.borrow_mut().push(id.clone());
        if let Some(meanwhile) = self.meanwhile {
            meanwhile(&id);
        }
        match self.holding.contains(&id) {
            true => Plan::Holds("a worktree".to_owned()),
            false => Plan::Goes(Going {
                sessions: contents.sessions,
                ..Going::default()
            }),
        }
    }

    fn carry_out(&self, deleting: &Deleting<'_>, going: Going) -> Vec<String> {
        if self.stuck.contains(&going.sessions[0]) {
            return vec!["stuck".to_owned()];
        }
        for id in &going.sessions {
            deleting.take_out(id).expect("taken out");
        }
        deleting.done(&going).expect("done");
        Vec::new()
    }
}

/// Delete until what is stored takes no more than `limit`.
fn down_to(limit: u64) -> StorageConfig {
    StorageConfig {
        over_limit: OverLimit::Delete,
        ..sized(limit)
    }
}

impl Home {
    fn delete(&self, limit: u64, host: &Host<'_>) -> Daily {
        self.delete_for(limit, host, None, Duration::from_secs(60))
    }

    fn delete_for(
        &self,
        limit: u64,
        host: &Host<'_>,
        spare: Option<&SessionId>,
        work: Duration,
    ) -> Daily {
        let when = (self.now, work);
        let config = down_to(limit);
        let spare = spare.cloned();
        daily_at(&self.store, &self.kinds, &config, host, spare, when)
            .expect("a pass")
            .expect("due")
    }

    /// What is stored once nothing is left to trim.
    fn bare(&self) -> u64 {
        self.trim_all();
        self.total()
    }
}

fn gone(trimmed: &Trimmed) -> Vec<&SessionId> {
    trimmed.deleted.iter().map(|gone| &gone.id).collect()
}

fn sorted<const N: usize>(ids: [&SessionId; N]) -> Vec<SessionId> {
    let mut ids: Vec<_> = ids.into_iter().cloned().collect();
    ids.sort();
    ids
}

#[test]
fn whole_sessions_go_only_when_trimming_was_not_enough_and_the_oldest_first() {
    let home = Home::new();
    let recent = home.session(1);
    let oldest = home.session(9);
    let agent = home.agent(8, &oldest);
    let middle = home.session(5);

    // Trimming alone makes room here.
    let host = Host::default();
    let done = home.delete(home.total() - 1, &host);
    assert_eq!(gone(&done.trimmed), [] as [&SessionId; 0]);
    assert!(!done.trimmed.freed.is_empty());
    assert!(host.asked.borrow().is_empty());

    let bare = home.bare();
    let mut home = home;
    home.now += DAY;
    let done = home.delete(bare - 1, &host);
    assert_eq!(
        gone(&done.trimmed),
        [&oldest],
        "with its agent, and no more"
    );
    assert_eq!(listed(&home), sorted([&recent, &middle]));
    assert!(!home.dir(&agent).exists());
    assert!(done.over.is_empty());
    assert!(
        home.total().abs_diff(done.trimmed.total) <= 8192,
        "what it says is what there is: {} and {}",
        done.trimmed.total,
        home.total()
    );
}

#[test]
fn a_session_that_is_open_kept_cut_off_or_spared_is_not_deleted() {
    let home = Home::new();
    let ids: Vec<_> = (0..5).map(|_| home.session(40)).collect();
    let [open, kept, cut_off, spared, free] = &ids[..] else {
        unreachable!()
    };
    let agent = home.agent(40, spared);
    let _open = home.store.lock_only(open).expect("the lock");
    keep(&home.store, kept, true).expect("kept");
    fs::write(home.dir(cut_off).join("reaped"), "").expect("a record");

    // An agent that is about to be opened spares the session it belongs to.
    let work = Duration::from_secs(60);
    let done = home.delete_for(1, &Host::default(), Some(&agent), work);
    assert_eq!(gone(&done.trimmed), [free]);
    assert!(done.trimmed.failed.is_empty());
    assert_eq!(listed(&home), sorted([open, kept, cut_off, spared, &agent]));
    assert!(done.over.iter().all(|unit| unit.top.id != *free));
}

#[test]
fn one_that_holds_work_or_cannot_be_read_is_passed_over_and_named() {
    let home = Home::new();
    let (holding, broken, free) = (home.session(9), home.session(8), home.session(7));
    // The first line still says whose log it is.
    let log = home.dir(&broken).join(EVENTS_FILE);
    let text = fs::read_to_string(&log).expect("the log");
    let first = text.lines().next().expect("a line");
    fs::write(&log, format!("{first}\nnonsense\n{first}\n")).expect("broken");
    let host = Host {
        holding: vec![holding.clone()],
        ..Host::default()
    };
    let done = home.delete(1, &host).trimmed;
    assert_eq!(gone(&done), [&free]);
    assert!(home.dir(&holding).exists() && home.dir(&broken).exists());
    let named: Vec<_> = done
        .holding
        .iter()
        .map(|held| (&held.id, &held.what[..]))
        .collect();
    assert!(named.contains(&(&holding, "a worktree")), "{named:?}");
}

#[test]
fn a_session_that_is_used_while_it_is_looked_at_stays() {
    let home = Home::new();
    let (top, other) = (home.session(9), home.session(8));
    let agent = home.agent(9, &top);
    let meanwhile = |id: &SessionId| {
        if *id == top {
            goes_on(&home, &agent, home.now);
        }
    };
    let host = Host {
        meanwhile: Some(&meanwhile),
        ..Host::default()
    };
    let done = home.delete(1, &host).trimmed;
    assert_eq!(gone(&done), [&other]);
    assert!(home.dir(&top).exists() && home.dir(&agent).exists());
}

/// One that ran out of time does not look at the same sessions again and again, and a
/// deletion that nobody was told of is told by the next.
#[test]
fn a_pass_that_was_cut_short_goes_on_and_tells_all_of_it() {
    let mut home = Home::new();
    let (holding, first, second) = (home.session(9), home.session(8), home.session(7));
    let bare = home.bare();
    let mut index = Index::read(&home.store);
    index.pass_over(&holding);
    index.delete(Gone {
        id: SessionId::from("01EARLIER"),
        title: None,
        bytes: 1,
    });
    let cut_short = Host::default();
    let done = home.delete_for(bare - 1, &cut_short, None, Duration::ZERO);
    assert!(done.trimmed.unfinished);
    assert_eq!(gone(&done.trimmed), [&SessionId::from("01EARLIER")]);
    assert!(cut_short.asked.borrow().is_empty());

    let host = Host::default();
    let done = home.delete(bare - 1, &host);
    assert_eq!(*host.asked.borrow(), std::slice::from_ref(&first));
    assert_eq!(
        gone(&done.trimmed),
        [&first],
        "and not the earlier one again"
    );

    // It was through, so all are looked at again.
    home.now += DAY;
    let host = Host::default();
    home.delete(1, &host);
    assert_eq!(*host.asked.borrow(), [holding, second]);
}

#[test]
fn what_a_person_did_not_see_is_not_deleted() {
    let home = Home::new();
    let (oldest, agreed) = (home.session(9), home.session(8));
    let by = |whole: Whole, dry_run: bool| {
        let wanted = Trim {
            whole,
            dry_run,
            ..Trim::by(&down_to(1))
        };
        trim(&home.store, &home.kinds, &wanted, &Host::default()).expect("a trim")
    };
    let would = by(Whole::Any, true);
    assert_eq!(gone(&would), [&oldest, &agreed]);
    assert_eq!(listed(&home), sorted([&oldest, &agreed]), "nothing went");
    let left = would.total;

    let done = by(Whole::Of(vec![agreed.clone()]), false);
    assert_eq!(gone(&done), [&agreed]);
    assert_eq!(listed(&home), std::slice::from_ref(&oldest));
    assert_eq!(by(Whole::None, false).deleted, []);
    let last = by(Whole::Any, false);
    assert_eq!((gone(&last), last.total), (vec![&oldest], left));
}

#[test]
fn what_is_still_there_of_a_deleted_session_is_said_and_out_of_sight() {
    let home = Home::new();
    let id = home.session(9);
    let host = Host {
        stuck: vec![id.clone()],
        ..Host::default()
    };
    let done = home.delete(1, &host).trimmed;
    assert_eq!(
        (gone(&done), &done.left),
        (vec![&id], &vec!["stuck".to_owned()])
    );
    assert!(listed(&home).is_empty());
}

#[test]
fn another_process_that_deletes_sessions_puts_it_off() {
    let home = Home::new();
    let id = home.session(9);
    let deleting = Deleting::begin(&home.store).expect("free");
    let done = home.delete(1, &Host::default());
    assert!(done.trimmed.unfinished && !done.trimmed.left.is_empty());
    drop(deleting);
    let done = home.delete(1, &Host::default());
    assert_eq!(gone(&done.trimmed), [&id]);
}

#[test]
fn what_would_be_deleted_is_what_is() {
    let home = Home::new();
    for days in [1, 9, 40] {
        home.session(days);
    }
    let kept = home.session(60);
    keep(&home.store, &kept, true).expect("kept");
    let bare = home.total() - 3 * 3 * 64 * 1024;
    for limit in [home.total(), bare * 9 / 10, 1] {
        let wanted = Trim {
            dry_run: true,
            ..Trim::by(&down_to(limit))
        };
        let survey = survey(&home.store, &home.kinds).expect("a survey");
        let due = survey.due_at(&wanted, home.now);
        let done = trim(&home.store, &home.kinds, &wanted, &Host::default()).expect("a dry run");
        let bytes = done.deleted.iter().map(|gone| gone.bytes).sum();
        assert_eq!(
            (due.deleted, due.deleted_bytes),
            (done.deleted.len(), bytes),
            "{limit}"
        );
    }
}
