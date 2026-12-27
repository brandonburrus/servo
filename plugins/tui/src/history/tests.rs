use super::*;

/// A directory of its own for one test.
///
/// It is made here, under a name nothing else holds. A name built from the
/// process id can already belong to whatever an earlier run left in the
/// temporary directory, and a leftover file cannot be cleared as a directory.
fn temporary() -> PathBuf {
    tempfile::Builder::new()
        .prefix("servo-agent-tui-history-")
        .tempdir()
        .expect("a temporary directory")
        .keep()
}

#[test]
fn a_walk_back_reaches_the_oldest_prompt_and_forward_returns_the_draft() {
    let mut history = History::at(None);
    history.push("one").unwrap();
    history.push("two").unwrap();
    assert_eq!(history.previous("half").as_deref(), Some("two"));
    assert_eq!(history.previous("half").as_deref(), Some("one"));
    assert_eq!(history.previous("half"), None);
    assert_eq!(history.next().as_deref(), Some("two"));
    assert_eq!(history.next().as_deref(), Some("half"));
    assert_eq!(history.next(), None);
}

/// A merge moves what this session typed to the end and can drop the oldest
/// prompt in the file, so the index a walk is on stops meaning what it meant:
/// the walk has to follow the prompt it had recalled, not the row it was on.
#[test]
fn a_flush_keeps_a_walk_on_the_prompt_it_had_recalled() {
    let path = temporary().join("history");
    write(&path, &["a".to_owned()]).unwrap();
    let mut history = History::at(Some(path.clone()));
    let elsewhere = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .unwrap();
    elsewhere.lock().unwrap();
    history.push("owed").unwrap();
    elsewhere.unlock().unwrap();
    // Another session saved a prompt since this one loaded the file.
    write(&path, &["a".to_owned(), "b".to_owned()]).unwrap();
    assert_eq!(history.previous("draft").as_deref(), Some("owed"));
    history.flush();
    assert_eq!(
        history.next().as_deref(),
        Some("draft"),
        "the prompt recalled is still the one below the draft"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A walk that is given up on is given up on whole: the draft it was started
/// from is the text that just got thrown away, so putting it back is putting
/// back what the user discarded.
/// What is sent while a prompt is recalled is often not what the person sent: a line that
/// waited goes, or one is put here to be recalled. The draft is still theirs to walk back to.
#[test]
fn a_prompt_kept_during_a_walk_leaves_the_walk_where_it_was() {
    let mut history = History::at(None);
    history.push("one").expect("kept");
    history.push("two").expect("kept");
    assert_eq!(history.previous("half").as_deref(), Some("two"));

    history.push("three").expect("kept");

    assert_eq!(history.next().as_deref(), Some("three"));
    assert_eq!(history.next().as_deref(), Some("half"));
}

/// Kept again, the recalled prompt is the newest, and nothing lies between it and the draft.
#[test]
fn a_recalled_prompt_kept_again_leads_straight_to_the_draft() {
    let mut history = History::at(None);
    history.push("one").expect("kept");
    history.push("two").expect("kept");
    assert_eq!(history.previous("half").as_deref(), Some("two"));
    assert_eq!(history.previous("half").as_deref(), Some("one"));

    history.push("one").expect("kept");

    assert_eq!(history.next().as_deref(), Some("half"));
}

/// A surface can be replaced while the person is walking, by a line that waited.
#[test]
fn a_walk_carries_over_to_the_history_that_replaces_this_one() {
    let path = temporary().join("history");
    let mut history = History::at(Some(path));
    history.push("one").expect("kept");
    history.push("two").expect("kept");
    assert_eq!(history.previous("half").as_deref(), Some("two"));

    let mut carried = history.carried();

    assert_eq!(carried.next().as_deref(), Some("half"));
}

#[test]
fn a_walk_that_is_given_up_forgets_the_prompt_it_started_from() {
    let mut history = History::at(None);
    history.push("one").unwrap();
    history.push("two").unwrap();
    assert_eq!(history.previous("half").as_deref(), Some("two"));
    history.reset();
    assert_eq!(history.next(), None, "there is no walk to move on");
    assert_eq!(history.previous("plain").as_deref(), Some("two"));
    assert_eq!(
        history.next().as_deref(),
        Some("plain"),
        "a new walk starts from the line typed into, not the one given up on"
    );
}

#[test]
fn a_prompt_typed_twice_is_kept_once_and_at_the_end() {
    let mut history = History::at(None);
    history.push("build").unwrap();
    history.push("test").unwrap();
    history.push("build").unwrap();
    assert_eq!(history.entries(), ["test", "build"]);
}

/// Another session's history write is a few lines on disk; waiting for it on
/// the drawing thread would freeze the surface for as long as it takes, so the
/// prompt is kept owed and merged by the next send instead.
#[test]
fn a_history_file_another_session_is_writing_is_left_for_the_next_send() {
    let path = temporary().join("history");
    let mut history = History::at(Some(path.clone()));
    history.push("first").unwrap();
    let elsewhere = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .expect("the lock file opens");
    elsewhere.lock().expect("the other session takes the lock");
    history
        .push("second")
        .expect("a held lock is not a failure");
    assert_eq!(
        read(&path).expect("the history reads"),
        ["first"],
        "the held file is left as the other session has it"
    );
    elsewhere.unlock().expect("the other session lets go");
    history
        .push("third")
        .expect("the owed prompt is written now");
    assert_eq!(
        read(&path).expect("the history reads"),
        ["first", "second", "third"]
    );
}

/// A prompt re-sent while the lock was held was typed again, so it is newer
/// than everything the file already holds. Leaving the file's copy where it
/// was would have it recall from the send that never reached disk.
#[test]
fn a_prompt_re_sent_after_a_lock_waits_at_the_newest_position() {
    let path = temporary().join("history");
    write(&path, &["build".to_owned(), "test".to_owned()]).unwrap();
    let mut history = History::at(Some(path.clone()));
    let elsewhere = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .unwrap();
    elsewhere.lock().unwrap();
    history.push("build").unwrap();
    elsewhere.unlock().unwrap();
    history.push("deploy").unwrap();
    assert_eq!(
        read(&path).expect("the history reads"),
        ["test", "build", "deploy"]
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A send that found the file locked and a session that then closed used to
/// lose the prompt: nothing tried again. Going idle and shutting down both
/// store what is owed, which is the last chance the session gets.
#[test]
fn a_flush_stores_what_a_locked_send_left_owed() {
    let path = temporary().join("history");
    fs::create_dir_all(path.parent().expect("a directory")).expect("the directory is made");
    let mut history = History::at(Some(path.clone()));
    let elsewhere = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .expect("the lock file opens");
    elsewhere.lock().expect("the other session takes the lock");
    history.push("owed").expect("a held lock is not a failure");
    history.flush();
    assert!(
        read(&path).expect("the history reads").is_empty(),
        "a flush that meets the lock leaves the prompt owed"
    );
    elsewhere.unlock().expect("the other session lets go");
    history.flush();
    assert_eq!(
        read(&path).expect("the history reads"),
        ["owed"],
        "the owed prompt is stored now"
    );
    history.flush();
    assert_eq!(
        read(&path).expect("the history reads"),
        ["owed"],
        "a flush with nothing owed writes nothing"
    );
}

/// Nothing is sent after these, so they are counted only when the file has them.
#[test]
fn lines_kept_unsent_are_counted_as_the_file_has_them() {
    let path = temporary().join("history");
    fs::create_dir_all(path.parent().expect("a directory")).expect("the directory is made");
    let lines = ["first", "", "second", "first"].map(str::to_owned);
    let mut history = History::at(Some(path.clone()));
    let elsewhere = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .expect("the lock file opens");
    elsewhere.lock().expect("the other session takes the lock");
    assert_eq!(history.keep(&lines), 0, "another session has the file");
    assert!(read(&path).expect("the history reads").is_empty());

    elsewhere.unlock().expect("the other session lets go");
    assert_eq!(history.keep(&lines), 2, "a line sent twice is kept once");
    assert_eq!(read(&path).expect("the history reads"), ["second", "first"]);
    assert_eq!(History::at(None).keep(&lines), 0, "there is no file");
}

/// A switch replaces the app, so a prompt typed into the session being left
/// goes with it unless it is carried, even though the file never took it.
#[test]
fn a_switch_carries_the_prompts_the_file_has_not_taken() {
    let path = temporary().join("history");
    fs::create_dir_all(path.parent().expect("a directory")).expect("the directory is made");
    let mut history = History::at(Some(path.clone()));
    history.push("saved").unwrap();
    let elsewhere = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .expect("the lock file opens");
    elsewhere.lock().expect("the other session takes the lock");
    history.push("owed").expect("a held lock is not a failure");
    let mut carried = history.carried();
    assert_eq!(
        carried.entries(),
        ["saved", "owed"],
        "the replacement recalls what the file never took"
    );
    elsewhere.unlock().expect("the other session lets go");
    carried.flush();
    assert_eq!(
        read(&path).expect("the history reads"),
        ["saved", "owed"],
        "and it is still owed to the file"
    );
}

/// Recall is a convenience, so a history that cannot be read is empty — but a
/// save must not treat what it could not read as nothing and write over it.
#[test]
fn a_history_that_cannot_be_read_is_not_written_over() {
    use std::io::Write as _;

    let path = temporary().join("history");
    fs::create_dir_all(path.parent().expect("a directory")).expect("the directory is made");
    let mut file = fs::File::create(&path).expect("the history is made");
    file.write_all(&[0xff, 0xfe, b'\n'])
        .expect("bytes are written");
    drop(file);
    let kept = fs::read(&path).expect("the history is read");
    let mut history = History::at(Some(path.clone()));
    let error = history
        .push("replacement")
        .expect_err("a history that cannot be read is not replaced");
    assert!(error.to_string().contains("was not saved"), "{error}");
    assert_eq!(
        fs::read(&path).expect("the history is read"),
        kept,
        "the unreadable history is left as it was"
    );
    fs::remove_dir_all(path.parent().expect("a directory")).ok();
}

/// The temporary is chosen with `create_new`, so a name already taken is
/// skipped rather than opened: a link there would otherwise be followed and the
/// file behind it truncated.
#[cfg(unix)]
#[test]
fn a_write_never_follows_a_link_left_where_a_temporary_goes() {
    use std::os::unix::fs::symlink;

    let path = temporary().join("history");
    let dir = path.parent().expect("a directory").to_owned();
    fs::create_dir_all(&dir).expect("the directory is made");
    let sentinel = dir.join("sentinel");
    fs::write(&sentinel, "keep me").expect("the sentinel is written");
    let decoy = dir.join(format!("history.tmp{}", std::process::id()));
    symlink(&sentinel, &decoy).expect("the link is made where the temporary goes");
    write(&path, &["first".to_owned()]).expect("the history is written");
    assert_eq!(
        fs::read_to_string(&sentinel).expect("the sentinel is read"),
        "keep me",
        "the file behind the link is untouched"
    );
    assert_eq!(read(&path).expect("the history reads"), ["first"]);
    assert!(decoy.is_symlink(), "the link is left for its owner");
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_prompt_typed_again_is_the_newest_one_in_the_file_too() {
    let path = temporary().join("history");
    let mut history = History::at(Some(path.clone()));
    history.push("build").unwrap();
    history.push("test").unwrap();
    history.push("build").unwrap();
    assert_eq!(history.entries(), ["test", "build"]);
    assert_eq!(
        History::at(Some(path)).entries(),
        ["test", "build"],
        "the file holds the same order, so the next session recalls it the same way"
    );
}

#[test]
fn what_is_stored_is_readable_by_the_next_session_and_private() {
    let path = temporary().join("history");
    let mut history = History::at(Some(path.clone()));
    history.push("first").unwrap();
    history.push("second").unwrap();
    assert_eq!(
        History::at(Some(path.clone())).entries(),
        ["first", "second"]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "history is private");
    }
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_prompt_of_several_lines_comes_back_whole() {
    let path = temporary().join("history");
    let mut history = History::at(Some(path.clone()));
    history.push("first\n\nsecond\\n stays").unwrap();
    history.push("plain").unwrap();
    assert_eq!(
        History::at(Some(path.clone())).entries(),
        ["first\n\nsecond\\n stays", "plain"]
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// Two sessions open at once: each loads the file before either sends, then
/// each sends. The second to send must not write its stale list over the first
/// session's prompt.
#[test]
fn a_prompt_saved_by_another_session_is_kept() {
    let path = temporary().join("history");
    let mut first = History::at(Some(path.clone()));
    let mut second = History::at(Some(path.clone()));
    first.push("from the first").unwrap();
    second.push("from the second").unwrap();
    assert_eq!(
        History::at(Some(path.clone())).entries(),
        ["from the first", "from the second"]
    );
    assert_eq!(second.entries(), ["from the first", "from the second"]);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A session merges what it typed into the file's own order, so a prompt
/// another session saved in the meantime stays where it was typed.
#[test]
fn a_merge_keeps_the_order_the_prompts_were_typed_in() {
    let path = temporary().join("history");
    let mut first = History::at(Some(path.clone()));
    let mut second = History::at(Some(path.clone()));
    first.push("a").unwrap();
    second.push("b").unwrap();
    first.push("c").unwrap();
    assert_eq!(
        History::at(Some(path.clone())).entries(),
        ["a", "b", "c"],
        "the prompt the other session saved is not moved ahead of what was typed after it"
    );
    assert_eq!(
        first.entries(),
        ["a", "b", "c"],
        "the session that saved last reads the same order the file has"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A second session that loaded a full history and then watched all of it be
/// evicted must not put it back: those prompts would land after everything the
/// first session saved and push all of that off the end of the file.
#[test]
fn a_full_history_holds_what_the_last_session_saved_not_what_it_evicted() {
    let path = temporary().join("history");
    let evicted: Vec<String> = (0..LIMIT).map(|index| format!("old {index}")).collect();
    write(&path, &evicted).unwrap();
    let mut second = History::at(Some(path.clone()));
    let saved: Vec<String> = (0..LIMIT).map(|index| format!("new {index}")).collect();
    write(&path, &saved).unwrap();
    second.push("from the second").unwrap();
    let stored = History::at(Some(path.clone()));
    assert_eq!(stored.entries().len(), LIMIT);
    assert_eq!(
        stored.entries()[0],
        "new 1",
        "the file keeps the first session's prompts, less the one the cap drops"
    );
    assert_eq!(stored.entries().last().unwrap(), "from the second");
    assert!(
        !stored
            .entries()
            .iter()
            .any(|entry| entry.starts_with("old ")),
        "a prompt evicted before this session sent anything is not one it typed"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn only_the_newest_prompts_are_kept() {
    let path = temporary().join("history");
    let mut history = History::at(Some(path.clone()));
    for index in 0..LIMIT + 5 {
        history.push(&format!("prompt {index}")).unwrap();
    }
    let stored = History::at(Some(path.clone()));
    assert_eq!(stored.entries().len(), LIMIT);
    assert_eq!(stored.entries()[0], "prompt 5");
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A count cap alone still lets a session rewrite megabytes on every send once
/// its prompts are large; the byte cap drops the oldest entries and keeps the
/// newest, including the one just sent.
#[test]
fn a_history_too_large_for_its_byte_cap_keeps_the_newest_prompts() {
    let path = temporary().join("history");
    let body = "x".repeat(BYTES / 4);
    let old: Vec<String> = (0..6).map(|index| format!("old {index} {body}")).collect();
    write(&path, &old).unwrap();
    let mut history = History::at(Some(path.clone()));
    history.push("newest").unwrap();
    let stored = History::at(Some(path.clone()));
    assert_eq!(stored.entries().last().map(String::as_str), Some("newest"));
    assert!(
        stored.entries().len() < old.len(),
        "old entries were evicted"
    );
    assert!(
        !stored
            .entries()
            .iter()
            .any(|entry| entry.starts_with("old 0 ")),
        "the oldest prompt is the first to go"
    );
    let bytes: usize = stored
        .entries()
        .iter()
        .map(|entry| escape(entry).len() + 1)
        .sum();
    assert!(
        bytes <= BYTES,
        "the stored history stays within its cap: {bytes}"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A prompt of its own that takes `bytes` of the file, its newline included.
fn sized(index: usize, bytes: usize) -> String {
    let name = format!("prompt {index} ");
    let body = "x".repeat(bytes - name.len() - 1);
    name + &body
}

/// The byte cap drops what does not fit and nothing else: a history that has just
/// passed it loses its few oldest prompts, not all but its few newest.
#[test]
fn a_history_just_over_its_byte_cap_loses_only_its_oldest_prompts() {
    let path = temporary().join("history");
    let typed: Vec<String> = (0..LIMIT).map(|index| sized(index, 264)).collect();
    write(&path, &typed[..LIMIT - 1]).unwrap();
    let mut history = History::at(Some(path.clone()));
    history.push(&typed[LIMIT - 1]).unwrap();
    let fits = BYTES / 264;
    assert_eq!(fits, 992, "all but the eight oldest fit");
    assert!(
        history.entries() == &typed[LIMIT - fits..],
        "{} prompts are recalled rather than the {fits} newest",
        history.entries().len()
    );
    assert!(
        read(&path).unwrap() == typed[LIMIT - fits..],
        "the file holds what the session recalls"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// Far past the cap, what is dropped is most of the history, and what is left
/// still has to fit.
#[test]
fn a_history_far_over_its_byte_cap_keeps_exactly_the_newest_that_fit() {
    let mut entries: Vec<String> = (0..LIMIT).map(|index| sized(index, 2048)).collect();
    let newest = entries[LIMIT - BYTES / 2048..].to_vec();
    trim(&mut entries);
    assert!(
        entries == newest,
        "{} prompts are kept rather than the {} newest",
        entries.len(),
        newest.len()
    );
}

/// The cap is measured as the file is written, so a newline counts as the two
/// bytes of its escape, and a history of exactly that size is within it.
#[test]
fn a_history_exactly_at_its_byte_cap_loses_nothing_until_one_more_byte() {
    let lines = format!("{}.", "\n".repeat(511));
    assert_eq!(escape(&lines).len() + 1, 1024);
    let full = vec![lines; BYTES / 1024];
    let mut entries = full.clone();
    trim(&mut entries);
    assert!(entries == full, "{} prompts are kept", entries.len());

    entries.last_mut().unwrap().push('.');
    let over = entries.clone();
    trim(&mut entries);
    assert!(
        entries == over[1..],
        "one byte over drops the oldest alone, not all but {}",
        entries.len()
    );
}

/// The prompt just sent has to be recallable whatever its size, but one that can
/// never fit must not cost the prompts that do: it is dropped by the next send, and
/// they are still there.
#[test]
fn a_prompt_larger_than_the_byte_cap_evicts_nothing_and_goes_with_the_next_send() {
    let path = temporary().join("history");
    let old: Vec<String> = (0..BYTES / 1024).map(|index| sized(index, 1024)).collect();
    write(&path, &old).unwrap();
    let mut history = History::at(Some(path.clone()));
    let huge = sized(old.len(), BYTES + 1);
    history.push(&huge).unwrap();
    let stored = read(&path).unwrap();
    assert_eq!(stored.len(), old.len() + 1, "a full history is kept whole");
    assert!(stored[..old.len()] == old && stored[old.len()] == huge);
    assert!(history.previous("").as_ref() == Some(&huge));

    history.push("after").unwrap();
    let stored = read(&path).unwrap();
    assert_eq!(stored.len(), old.len(), "only what does not fit is dropped");
    assert!(stored[..old.len() - 1] == old[1..], "the oldest made room");
    assert_eq!(stored.last().unwrap(), "after");
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A prompt of exactly the cap fits, alone, so it is counted like any other.
#[test]
fn a_prompt_of_exactly_the_byte_cap_is_counted_against_it() {
    let full = sized(1, BYTES);
    let mut entries = vec!["before".to_owned(), full.clone()];
    trim(&mut entries);
    assert!(entries == [full], "{} prompts are kept", entries.len());
}

/// A prompt on its way out takes no place from the count either, or a full history
/// would lose a prompt to one that is not kept.
#[test]
fn a_prompt_larger_than_the_byte_cap_takes_no_place_in_the_count() {
    let mut entries: Vec<String> = (1..LIMIT).map(|index| format!("prompt {index}")).collect();
    let kept = entries.clone();
    entries.push(sized(LIMIT, BYTES + 1));
    entries.push("after".to_owned());
    trim(&mut entries);
    assert_eq!(entries.len(), LIMIT);
    assert_eq!(entries[..LIMIT - 1], kept);
    assert_eq!(entries[LIMIT - 1], "after");
}

/// The next send can be another session's, and it leaves what was there before the
/// prompt that did not fit.
#[test]
fn a_prompt_too_large_for_one_session_costs_another_nothing() {
    let path = temporary().join("history");
    write(&path, &["before".to_owned()]).unwrap();
    let mut first = History::at(Some(path.clone()));
    let mut second = History::at(Some(path.clone()));
    first.push(&sized(0, BYTES + 1)).unwrap();
    second.push("from the second").unwrap();
    assert!(read(&path).unwrap() == ["before", "from the second"]);
    first.push("from the first").unwrap();
    assert!(first.entries() == ["before", "from the second", "from the first"]);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// The file is every session's, so the send that takes it past the cap must not
/// cost the other session its prompts.
#[test]
fn a_cap_passed_across_two_sessions_drops_only_the_oldest_prompt() {
    let path = temporary().join("history");
    let old: Vec<String> = (0..BYTES / 264).map(|index| sized(index, 264)).collect();
    write(&path, &old).unwrap();
    let mut first = History::at(Some(path.clone()));
    let mut second = History::at(Some(path.clone()));
    first.push("from the first").unwrap();
    assert_eq!(read(&path).unwrap().len(), old.len() + 1, "it still fits");
    let last = sized(old.len(), 264);
    second.push(&last).unwrap();

    let mut next = History::at(Some(path.clone()));
    assert_eq!(next.previous("").as_deref(), Some(last.as_str()));
    assert_eq!(next.previous("").as_deref(), Some("from the first"));
    let mut recalled = 0;
    while let Some(prompt) = next.previous("") {
        recalled += 1;
        assert_eq!(prompt, old[old.len() - recalled]);
    }
    assert_eq!(recalled, old.len() - 1, "only the oldest prompt is dropped");
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_prompts_of_a_deleted_session_leave_the_file() {
    let home = tempfile::tempdir().expect("temp dir");
    let path = home.path().join("history");
    assert!(forget(home.path(), &["one".to_owned()]).is_ok());
    assert!(!path.exists());

    let mut history = History::at(Some(path.clone()));
    for prompt in ["one", "two\nlines", "three"] {
        history.push(prompt).expect("stored");
    }
    let gone = ["two\nlines".to_owned(), "one".to_owned()];
    forget(home.path(), &gone).expect("forgotten");
    assert_eq!(History::at(Some(path.clone())).entries(), ["three"]);

    let locked = Lock::take(&path).expect("a lock").expect("it is free");
    let waited = forget(home.path(), &["three".to_owned()]).expect_err("it is being written");
    assert_eq!(waited.kind(), std::io::ErrorKind::WouldBlock);
    drop(locked);
}
