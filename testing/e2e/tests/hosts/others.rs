//! One session asks another what it knows, writes to it, and waits for it.

use super::commands::DOWN;
use super::terminal::Terminal;
use super::*;

const QUESTION: &str = "Which store did you choose, and why?";
/// What the copy is asked begins with this.
const FRAME: &str = "Another session of the user's has a question for this one.";

/// A terminal whose session has settled on a store, and the start of its ID.
fn knows(home: &Home, mock: &Mock) -> (Terminal, String) {
    let args = ["-p", "choose a store for the limiter"];
    let mut terminal = Terminal::open(home.path(), mock, &args);
    terminal.wait_for("Redis it is.");
    terminal.wait_until_idle();
    let id = home.host().session.to_string();
    (terminal, id)
}

fn ask(id: &str) -> String {
    format!("session ask {id} \"{QUESTION}\"")
}

fn send(id: &str, message: &str) -> String {
    format!("session send {id} \"{message}\"")
}

/// The log of the session `id`.
fn log(home: &Home, id: &str) -> String {
    let folders = std::fs::read_dir(home.servo().join("sessions")).expect("sessions");
    let folder = folders
        .map(|entry| entry.expect("an entry").path())
        .find(|path| path.to_string_lossy().contains(id))
        .expect("the session has a folder");
    std::fs::read_to_string(folder.join("events.jsonl")).expect("a log")
}

#[test]
fn an_open_session_answers_from_a_copy_and_its_model_never_reads_the_question() {
    let home = Home::new();
    let theirs = Mock::start(vec![
        says("Redis it is."),
        says("Redis, because it counts across machines."),
        says("Tests are next."),
    ]);
    let (mut there, id) = knows(&home, &theirs);
    let ours = Mock::start(vec![
        calls("session ls"),
        calls(&ask(&id)),
        says("So it is Redis."),
    ]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "find out about the store"]);
    here.wait_for("So it is Redis.");
    here.wait_until_idle();

    let asked = ours.requests();
    let listed = asked[1].to_string();
    assert!(
        listed.contains("BRANCH") && listed.contains("idle"),
        "{listed}"
    );
    let told = asked[2].to_string();
    assert!(told.contains("it counts across machines"), "{told}");

    // The copy has the whole conversation, and the question last.
    let copy = theirs.requests()[1].clone();
    let messages = copy["messages"].as_array().expect("messages");
    let last = messages.last().expect("a question").to_string();
    assert!(last.contains(FRAME) && last.contains(QUESTION), "{last}");
    assert!(copy.to_string().contains("choose a store for the limiter"));

    there.catch_up();
    there.wait_for("asked: Which store did you choose");
    there.type_at("go on");
    there.press_until("\r", "Tests are next.");
    there.wait_until_idle();
    let after = theirs.requests()[2].to_string();
    assert!(!after.contains(QUESTION), "{after}");

    // Whoever asks pays.
    let our_id = home
        .hosts()
        .into_iter()
        .map(|host| host.session.to_string())
        .find(|other| *other != id)
        .expect("two run");
    let (paid, theirs_log) = (log(&home, &our_id), log(&home, &id));
    assert!(paid.contains(r#""purpose":"ask""#), "{paid}");
    assert!(!theirs_log.contains(r#""purpose":"ask""#), "{theirs_log}");
    assert!(theirs_log.contains("session.asked"), "{theirs_log}");
    assert!(ours.failures().is_empty() && theirs.failures().is_empty());
    drop((here, there));
    home.stop_all();
}

#[test]
fn a_saved_session_is_read_from_its_log_and_stays_saved() {
    let home = Home::new();
    let theirs = Mock::start(vec![says("Redis it is.")]);
    let (there, id) = knows(&home, &theirs);
    drop(there);
    home.stop_all();
    let before = log(&home, &id);

    let ours = Mock::start(vec![
        calls(&ask(&id)),
        // One that calls a command is asked again, once.
        calls("cat notes.md"),
        says("Redis, because it counts across machines."),
        says("So it is Redis."),
    ]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "find out about the store"]);
    here.wait_for("So it is Redis.");
    here.wait_until_idle();
    let asked = ours.requests();
    assert!(
        asked[1]
            .to_string()
            .contains("choose a store for the limiter")
    );
    let again = asked[2].to_string();
    assert!(again.contains("Your last try called a command."), "{again}");
    assert!(asked[3].to_string().contains("it counts across machines"));
    assert_eq!(home.hosts().len(), 1);
    assert_eq!(log(&home, &id), before);
    assert!(ours.failures().is_empty(), "{:?}", ours.failures());
    drop(here);
    home.stop_all();
}

#[test]
fn a_question_too_many_is_refused_until_the_user_writes() {
    let home = Home::new();
    let config = r#"{"experimental": {"session_message_limit": 1}}"#;
    std::fs::write(home.servo().join("config.json"), config).expect("a config");
    let theirs = Mock::start(vec![says("Redis it is.")]);
    let (there, id) = knows(&home, &theirs);
    drop(there);
    home.stop_all();
    let ours = Mock::start(vec![
        calls(&ask(&id)),
        says("Redis."),
        calls(&ask(&id)),
        says("That was one too many."),
    ]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "find out about the store"]);
    here.wait_for("That was one too many.");
    here.wait_until_idle();
    let told = ours.requests()[3].to_string();
    assert!(told.contains("which is the limit"), "{told}");
    drop(here);
    home.stop_all();
}

#[test]
fn manual_shows_the_whole_question_and_lists_without_one() {
    let home = Home::new();
    let theirs = Mock::start(vec![says("Redis it is."), says("Redis.")]);
    let (there, id) = knows(&home, &theirs);
    let ours = Mock::start(vec![
        calls("session ls"),
        calls(&ask(&id)),
        says("So it is Redis."),
    ]);
    let args = ["--permissions", "manual", "-p", "find out about the store"];
    let mut here = Terminal::open(home.path(), &ours, &args);
    here.wait_for("Ask another session?");
    here.wait_for(QUESTION);
    assert_eq!(theirs.received(), 1);
    here.mark(DOWN, "Once");
    here.press_until_gone("\r", "Ask another session?");
    here.wait_for("So it is Redis.");
    here.wait_until_idle();
    drop((here, there));
    home.stop_all();
}

/// One answer runs the whole line.
#[test]
fn manual_shows_what_else_is_on_the_line_of_a_question() {
    let home = Home::new();
    let theirs = Mock::start(vec![says("Redis it is.")]);
    let (there, id) = knows(&home, &theirs);
    let line = format!("{}; touch made.txt", ask(&id));
    let ours = Mock::start(vec![calls(&line), says("Then not.")]);
    let args = ["--permissions", "manual", "-p", "find out about the store"];
    let mut here = Terminal::open(home.path(), &ours, &args);
    here.wait_for("Run this command?");
    here.wait_for("touch made.txt");
    drop((here, there));
    home.stop_all();
}

/// Its own limits count, and not what the session that asks was started with.
#[test]
fn a_saved_session_could_read_what_is_closed_to_this_one() {
    let home = Home::new();
    let theirs = Mock::start(vec![says("Redis it is.")]);
    let (there, id) = knows(&home, &theirs);
    drop(there);
    home.stop_all();
    let ours = Mock::start(vec![calls(&ask(&id)), says("Then not.")]);
    let rule = r#"permissions.files={"clients/**": {"read": "deny"}}"#;
    let args = ["-c", rule, "-p", "find out about the store"];
    let mut here = Terminal::open(home.path(), &ours, &args);
    here.wait_for("Then not.");
    let told = ours.requests()[1].to_string();
    assert!(
        told.contains("this session has a rule about reading"),
        "{told}"
    );
    here.wait_until_idle();
    drop(here);
    home.stop_all();
}

/// Whoever asks pays for the request, also when nobody waits for its answer.
#[test]
fn a_question_that_is_given_up_still_counts_here() {
    let home = Home::new();
    let theirs = Mock::start(vec![says("Redis it is."), slowly().0]);
    let (there, id) = knows(&home, &theirs);
    let ours = Mock::start(vec![
        calls(&format!("timeout 1 {}", ask(&id))),
        says("It took too long."),
    ]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "find out about the store"]);
    here.wait_for("It took too long.");
    let our_id = home
        .hosts()
        .into_iter()
        .map(|host| host.session.to_string())
        .find(|other| *other != id)
        .expect("two run");
    eventually("what it used is counted", || {
        log(&home, &our_id).contains(r#""purpose":"ask""#)
    });
    here.wait_until_idle();
    drop((here, there));
    home.stop_all();
}

#[test]
fn a_user_who_turned_messages_off_has_no_command_and_is_not_found() {
    let home = Home::new();
    let config = home.servo().join("config.json");
    std::fs::write(&config, r#"{"experimental": {"session_messages": "off"}}"#).expect("a config");
    let theirs = Mock::start(vec![says("Redis it is.")]);
    let (there, id) = knows(&home, &theirs);
    let prompt = theirs.requests()[0].to_string();
    assert!(!prompt.contains("- session:"), "{prompt}");

    std::fs::remove_file(&config).expect("the config goes");
    let ours = Mock::start(vec![calls(&ask(&id)), says("It takes none.")]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "find out about the store"]);
    here.wait_for("It takes none.");
    let asked = ours.requests();
    assert!(asked[0].to_string().contains("session: Use when another"));
    let told = asked[1].to_string();
    assert!(told.contains("takes no questions"), "{told}");
    here.wait_until_idle();
    drop((here, there));
    home.stop_all();
}

/// Nobody would watch it there.
#[test]
fn a_run_has_no_other_sessions() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("session ls"), says("Then not.")]);
    let ran = home.servo_at(home.path(), &mock, &["run", "look around"]);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "Then not.\n");
    let requests = mock.requests();
    assert!(
        !requests[0]
            .to_string()
            .contains("session: Use when another")
    );
    assert!(!requests[1].to_string().contains("TOKENS"));
}

#[test]
fn an_and_in_a_message_tells_the_model_which_session_is_meant() {
    let home = Home::new();
    let theirs = Mock::start(vec![says("Redis it is.")]);
    let (there, id) = knows(&home, &theirs);
    let ours = Mock::start(vec![says("Hello."), says("I will ask it.")]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "hello"]);
    here.wait_for("Hello.");
    here.wait_until_idle();
    here.type_at("do as &choose");
    here.wait_for("idle ·");
    here.press_until("\r", "do as &\"choose a store for the limiter\"");
    here.type_at("did");
    here.press_until("\r", "I will ask it.");
    here.wait_until_idle();
    let told = ours.requests()[1].to_string();
    let written = r#"&\"choose a store for the limiter\""#;
    assert!(told.contains(&format!("do as {written} did")), "{told}");
    let short = told.split("- &").nth(1).expect("a line of the note");
    let short = short.split("is session ").nth(1).expect("its ID");
    let short = short.split(',').next().expect("the ID ends");
    assert!(id.starts_with(short) && !short.is_empty(), "{short}");
    assert!(told.contains(&format!("session ask {short} ")), "{told}");
    assert_eq!(theirs.requests().len(), 1, "nothing was sent there");
    drop((here, there));
    home.stop_all();
}

#[test]
fn a_message_holds_the_other_session_to_the_limits_of_this_one_until_the_user_writes() {
    let home = Home::new();
    let theirs = Mock::start(vec![
        says("Redis it is."),
        calls("touch first.txt"),
        says("The type is taken over."),
        calls("touch second.txt"),
        says("That is done too."),
    ]);
    let args = ["--permissions", "all", "-p", "choose a store"];
    let mut there = Terminal::open(home.path(), &theirs, &args);
    there.wait_for("Redis it is.");
    there.wait_until_idle();
    let id = home.host().session.to_string();

    let ours = Mock::start(vec![
        calls(&send(&id, "Policy takes a Duration now.")),
        says("It knows."),
    ]);
    let args = ["--permissions", "manual", "-p", "change the type"];
    let mut here = Terminal::open(home.path(), &ours, &args);
    here.wait_for("Send this message to another session?");
    here.wait_for("Policy takes a Duration now.");
    here.mark(DOWN, "Once");
    here.press_until_gone("\r", "Send this message to another session?");
    here.wait_for("It knows.");
    here.wait_until_idle();
    let told = ours.requests()[1].to_string();
    assert!(told.contains("which starts a turn on it."), "{told}");

    // It runs everything without a question otherwise.
    there.catch_up();
    there.wait_for("Run this command?");
    let read = theirs.requests()[1].to_string();
    for part in [
        "It is not from the user",
        "Policy takes a Duration now.",
        "sent this message. If it needs an answer",
    ] {
        assert!(read.contains(part), "{part}: {read}");
    }
    there.mark(DOWN, "Once");
    there.press_until_gone("\r", "Run this command?");
    there.wait_for("The type is taken over.");
    there.wait_until_idle();
    there.type_at("go on");
    there.press_until("\r", "That is done too.");
    there.wait_until_idle();
    assert!(!there.text().contains("Run this command?"));

    let held = log(&home, &id);
    assert!(held.contains("session.held") && held.contains("session.released"));
    let our_id = home
        .hosts()
        .into_iter()
        .map(|host| host.session.to_string())
        .find(|other| *other != id)
        .expect("two run");
    assert!(log(&home, &our_id).contains("session.sent"));
    assert!(theirs.failures().is_empty(), "{:?}", theirs.failures());
    drop((here, there));
    home.stop_all();
}

#[test]
fn a_message_too_many_and_one_to_a_saved_session_are_refused() {
    let home = Home::new();
    let config = r#"{"experimental": {"session_message_limit": 1}}"#;
    std::fs::write(home.servo().join("config.json"), config).expect("a config");
    let theirs = Mock::start(vec![says("Redis it is."), says("I see.")]);
    let (mut there, id) = knows(&home, &theirs);
    let ours = Mock::start(vec![
        calls(&send(&id, "The type changed.")),
        calls(&send(&id, "Did you see it?")),
        says("That was one too many."),
        calls(&send(&id, "Hello?")),
        says("It is saved."),
    ]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "change the type"]);
    here.wait_for("That was one too many.");
    here.wait_until_idle();
    let told = ours.requests()[2].to_string();
    assert!(
        told.contains("1 messages went between these two sessions"),
        "{told}"
    );
    there.catch_up();
    there.wait_for("I see.");
    there.wait_until_idle();
    let asked = theirs.requests().len();
    drop(there);
    let record = home
        .hosts()
        .into_iter()
        .find(|host| host.session.to_string() == id)
        .expect("it runs");
    stop(&record);
    eventually("the host ended", || !runs(record.pid));
    here.type_at("try again");
    here.press_until("\r", "It is saved.");
    here.wait_until_idle();
    let told = ours.requests()[4].to_string();
    assert!(told.contains("it is saved, not open"), "{told}");
    assert_eq!(theirs.requests().len(), asked);
    drop(here);
    home.stop_all();
}

/// A session that works until `go.txt` is there, and then runs `line`.
fn works(home: &Home, line: &str, after: &str) -> (Mock, Terminal, String) {
    let gate = format!("until [ -e go.txt ]; do sleep 0.1; done; {line}");
    let mock = Mock::start(vec![calls(&gate), says(after)]);
    let args = ["--permissions", "all", "-p", "limit the requests"];
    let terminal = Terminal::open(home.path(), &mock, &args);
    eventually("it is at work", || mock.received() == 1);
    let id = home.host().session.to_string();
    (mock, terminal, id)
}

fn go(home: &Home) {
    std::fs::write(home.path().join("go.txt"), "").expect("the file is written");
}

#[test]
fn a_wake_fires_once_the_other_session_is_done_and_two_never_wait_for_each_other() {
    let home = Home::new();
    let (theirs, mut there, id) = works(&home, "wake $(cat other.txt)", "31 tests pass.");
    let ours = Mock::start(vec![
        calls(&format!("wake {id}")),
        says("I rebase as soon as it is done."),
        says("Now it is rebased."),
        calls(&format!("wake {id}")),
        says("It is done already."),
    ]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "rebase after the other one"]);
    here.wait_for("I rebase as soon as it is done.");
    let told = ours.requests()[1].to_string();
    assert!(told.contains("wake armed for session"), "{told}");
    here.wait_for("& Waiting for limit the requests");
    there.catch_up();
    there.wait_for("& rebase after the other one waits for this");

    let hosts = home.hosts().into_iter();
    let our_id = hosts
        .map(|host| host.session.to_string())
        .find(|other| *other != id)
        .expect("two run");
    std::fs::write(home.path().join("other.txt"), &our_id).expect("the ID is written");
    go(&home);
    there.wait_for("31 tests pass.");
    let refused = theirs.requests()[1].to_string();
    assert!(
        refused.contains("it is waiting for this session, so neither could finish"),
        "{refused}"
    );

    here.catch_up();
    here.wait_for("Servo continued after limit the requests finished");
    here.wait_for("& limit the requests finished: 31 tests pass.");
    here.wait_for("Now it is rebased.");
    here.wait_until_idle();
    let woken = ours.requests()[2].to_string();
    for part in [" finished.", "It is not from the user", "31 tests pass."] {
        assert!(woken.contains(part), "{part}: {woken}");
    }
    assert!(log(&home, &our_id).contains("session.held"));

    here.type_at("once more");
    here.press_until("\r", "It is done already.");
    here.wait_until_idle();
    let told = ours.requests()[4].to_string();
    assert!(
        told.contains("has finished already; no wake armed"),
        "{told}"
    );
    assert!(ours.failures().is_empty(), "{:?}", ours.failures());
    drop((here, there));
    home.stop_all();
}

#[test]
fn a_wake_waits_for_the_answer_of_the_user_and_brings_the_limits_along() {
    let home = Home::new();
    let theirs = Mock::start(vec![calls("touch first.txt"), says("The limiter is in.")]);
    let args = ["--permissions", "manual", "-p", "limit the requests"];
    let mut there = Terminal::open(home.path(), &theirs, &args);
    there.wait_for("Run this command?");
    let id = home.host().session.to_string();
    let ours = Mock::start(vec![
        calls(&format!("wake {id}")),
        says("I wait."),
        calls("touch second.txt"),
        says("Then not."),
    ]);
    let args = ["--permissions", "all", "-p", "rebase after the other one"];
    let mut here = Terminal::open(home.path(), &ours, &args);
    here.wait_for("which needs you");
    assert_eq!(ours.requests().len(), 2);
    there.mark(DOWN, "Once");
    there.press_until_gone("\r", "Run this command?");
    there.wait_for("The limiter is in.");
    // It runs everything without a question otherwise.
    here.catch_up();
    here.wait_for("Run this command?");
    here.wait_for("touch second.txt");
    drop((here, there));
    home.stop_all();
}

#[test]
fn a_wake_tells_of_a_session_whose_process_was_killed_and_of_time_that_is_up() {
    let home = Home::new();
    let (_theirs, there, id) = works(&home, "true", "31 tests pass.");
    let ours = Mock::start(vec![
        calls(&format!("wake {id} --within 1s")),
        says("I wait a second."),
        calls(&format!("wake {id}")),
        says("I wait on."),
        says("It is gone."),
    ]);
    let mut here = Terminal::open(home.path(), &ours, &["-p", "rebase after the other one"]);
    here.wait_for("I wait on.");
    let told = ours.requests()[2].to_string();
    assert!(
        told.contains("1s is up. Session ") && told.contains(" is still at work."),
        "{told}"
    );
    let record = home
        .hosts()
        .into_iter()
        .find(|host| host.session.to_string() == id)
        .expect("it runs");
    signal(record.pid, "KILL");
    here.wait_for("It is gone.");
    let told = ours.requests()[4].to_string();
    assert!(told.contains(" ended with an error."), "{told}");
    here.wait_until_idle();
    go(&home);
    drop((here, there));
    home.stop_all();
}
