use std::path::PathBuf;

use serde_json::json;
use servo_agent_plugin_sdk::{HostPort, PermissionPattern};

use super::super::state::Remembered;
use super::*;

fn limits(mode: PermissionMode) -> SessionLimits {
    SessionLimits::new(mode, "/work/there").with_read_only_commands(true)
}

fn entry(kind: PermissionKind, pattern: &str, verdict: PermissionVerdict) -> PermissionEntry {
    let mut found = PermissionPattern::command(pattern);
    found.kind = kind;
    if kind == PermissionKind::File {
        found.access = Some(PermissionAccess::Write);
    }
    PermissionEntry::new(found, verdict, None)
}

fn posture(network: NetworkPolicy) -> SandboxPosture {
    SandboxPosture::new(
        "seatbelt".to_owned(),
        true,
        true,
        "confined".to_owned(),
        None,
        Vec::new(),
        Vec::new(),
        network,
        None,
        false,
        0,
    )
}

fn hosts(allow: &[&str]) -> NetworkPolicy {
    let mut policy = NetworkPolicy::default();
    policy.mode = NetworkMode::Allowlist;
    policy.allow = allow
        .iter()
        .map(|host| HostPort::parse(host).expect("a host"))
        .collect();
    policy
}

fn open() -> NetworkPolicy {
    let mut policy = NetworkPolicy::default();
    policy.mode = NetworkMode::Open;
    policy
}

#[test]
fn the_stricter_mode_holds_whichever_session_has_it() {
    let after = |own, theirs| {
        let mut written = Written::default();
        written.add(limits(theirs));
        let mut policy = Policy {
            mode: own,
            ..Policy::default()
        };
        written.apply(&mut policy, None);
        policy.mode
    };
    let (manual, auto, all) = (
        PermissionMode::Manual,
        PermissionMode::Auto,
        PermissionMode::All,
    );
    assert_eq!(after(all, auto), auto);
    assert_eq!(after(all, manual), manual);
    assert_eq!(after(manual, all), manual);
    assert_eq!(after(auto, all), auto);
}

#[test]
fn entries_only_narrow_and_relative_ones_stay_in_their_checkout() {
    let mut written = Written::default();
    written.add(limits(PermissionMode::All).with_entries(vec![
        entry(PermissionKind::Command, "rm *", PermissionVerdict::Allow),
        entry(
            PermissionKind::Command,
            "git push *",
            PermissionVerdict::Deny,
        ),
        entry(PermissionKind::File, "infra/**", PermissionVerdict::Ask),
    ]));
    let hold = |here: &str| {
        let mut policy = Policy::default();
        written.apply(&mut policy, Some(Path::new(here)));
        policy
    };
    let elsewhere = hold("/work/here");
    assert_eq!(elsewhere.commands.len(), 1);
    assert_eq!(elsewhere.commands[0].verdict, PermissionVerdict::Deny);
    assert_eq!(
        elsewhere.files[0].rule.pattern.as_str(),
        "/work/there/infra/**"
    );
    let same = hold("/work/there");
    assert_eq!(same.files[0].rule.pattern.as_str(), "infra/**");
}

#[test]
fn a_closed_path_is_closed_with_all_below_it() {
    let closed = |path: &str| limits(PermissionMode::All).with_closed(vec![PathBuf::from(path)]);
    let mut written = Written::default();
    written.add(closed("/secret"));
    let mut policy = Policy::default();
    written.apply(&mut policy, None);
    let found: Vec<_> = policy
        .files
        .iter()
        .map(|file| (file.rule.pattern.as_str(), file.rule.verdict))
        .collect();
    assert_eq!(found.len(), 4);
    assert!(found.contains(&("/secret", PermissionVerdict::Deny)));
    assert!(found.contains(&("/secret/**", PermissionVerdict::Deny)));
    // It would close something else than what it names.
    assert!(check(&closed("/a[b]"), None).is_err());
}

#[test]
fn a_sandbox_is_needed_where_the_one_that_wrote_has_one() {
    let confined = limits(PermissionMode::All)
        .with_sandboxed(true)
        .with_network(Some(open()))
        .with_closed(vec![PathBuf::from("/a/b"), PathBuf::from("/c")]);
    assert!(holdable(confined.clone(), None, Some(&[])).is_none());
    let mut loose = posture(open());
    loose.sandboxed = false;
    assert!(holdable(confined.clone(), Some(&loose), Some(&[])).is_none());
    // Which paths are closed here is not known.
    assert!(holdable(confined.clone(), Some(&posture(open())), None).is_none());
    let held = holdable(
        confined,
        Some(&posture(open())),
        Some(&[PathBuf::from("/a")]),
    );
    let held = held.expect("both are confined");
    assert_eq!(held.closed, [PathBuf::from("/c")]);
    assert!(!held.offline);
}

#[test]
fn a_session_without_a_sandbox_holds_no_other_one_to_paths_or_hosts() {
    let loose = limits(PermissionMode::All).with_closed(vec![PathBuf::from("/a")]);
    let held = holdable(loose.clone(), None, None).expect("nothing needs a sandbox");
    assert!(held.closed.is_empty());
    // Being offline is what a sandbox does.
    assert!(holdable(loose.with_offline(true), None, None).is_none());
}

#[test]
fn a_wider_network_is_taken_away() {
    let goes_offline = |own: NetworkPolicy, theirs: NetworkPolicy| {
        let limits = limits(PermissionMode::All)
            .with_sandboxed(true)
            .with_network(Some(theirs));
        let held = holdable(limits, Some(&posture(own)), Some(&[]));
        held.expect("both are confined").offline
    };
    assert!(!goes_offline(hosts(&["a.dev"]), hosts(&["a.dev", "b.dev"])));
    assert!(goes_offline(hosts(&["a.dev", "c.dev"]), hosts(&["a.dev"])));
    assert!(goes_offline(open(), hosts(&["a.dev"])));
    assert!(!goes_offline(hosts(&["a.dev"]), open()));
    let mut off = NetworkPolicy::default();
    off.mode = NetworkMode::Off;
    assert!(!goes_offline(off.clone(), hosts(&[])));
    assert!(goes_offline(hosts(&["a.dev"]), off));
    // What is refused there has to be refused here.
    let mut denies = open();
    denies.deny = vec![HostPort::parse("evil.dev").expect("a host")];
    assert!(goes_offline(open(), denies.clone()));
    assert!(!goes_offline(denies.clone(), denies));
    // So does a port on this computer.
    let mut connects = open();
    connects.connect = vec![5432];
    assert!(goes_offline(connects, open()));
}

/// A session that is opened again is held as it was, and has lost what its owner allowed
/// before the message came.
#[test]
fn a_log_gives_back_what_holds_and_what_the_owner_allowed_since() {
    let granted = |id: &str, port: u16| {
        [
            json!({"type": "grant.requested", "grant_id": id, "call_id": "c",
                   "request": {"type": "listen", "ports": [port], "command": "serve"}}),
            json!({"type": "grant.resolved", "grant_id": id, "decision": "session",
                   "by": "user"}),
        ]
    };
    let held =
        json!({"type": "session.held", "from": "s", "limits": limits(PermissionMode::Manual)});
    let read = |events: &[serde_json::Value]| -> Remembered {
        let events = events.iter().zip(1..).map(|(event, seq)| {
            let mut event = event.clone();
            event["seq"] = json!(seq);
            event["ts"] = json!("2026-12-09T10:00:00.000Z");
            serde_json::from_value(event).expect("an event")
        });
        Remembered::from_events(&events.collect::<Vec<_>>())
    };

    let [asked, allowed] = granted("g1", 3000);
    let [asks, allows] = granted("g2", 4000);
    let mut events = vec![asked, allowed];
    assert_eq!(read(&events).granted.listen, [3000]);
    events.push(held);
    let after = read(&events);
    assert!(!after.written.is_empty());
    assert!(after.granted.listen.is_empty());

    events.extend([
        json!({"type": "session.released", "mode": "auto"}),
        asks,
        allows,
    ]);
    let after = read(&events);
    assert!(after.written.is_empty());
    assert_eq!(after.granted.listen, [4000]);
    events.push(json!({"type": "grant.forgotten", "port": 4000}));
    assert!(read(&events).granted.listen.is_empty());
}
