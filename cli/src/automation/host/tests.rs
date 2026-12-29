use std::io::Write as _;

use serde_json::{Value, json};

use super::*;
use crate::host::tests::STORED;
use crate::tests::{in_throwaway_home, store_session};

#[test]
fn a_project_makes_a_mode_only_stricter_and_nobody_gets_auto_unasked() {
    use PermissionMode::{All, Auto, Manual};
    let strictest = [All, Auto, Manual].into_iter().max().expect("one");
    // Without a word in the file it is the owner's own.
    assert_eq!(mode(None, All, All), All);
    assert_eq!(mode(None, Auto, Auto), Manual);
    // The file wins over the owner's, whatever that is.
    assert_eq!(mode(Some(All), Manual, Manual), All);
    assert_eq!(mode(Some(Manual), All, All), Manual);
    // What the project adds is never lost.
    assert_eq!(mode(Some(All), All, strictest), strictest);
    assert_eq!(mode(None, All, strictest), strictest);
}

#[test]
fn a_definition_that_changed_has_another_digest() {
    let mut spec = ChildSpec::new("");
    let before = digest(&spec);
    assert_eq!(digest(&spec.clone()), before);
    spec.model = Some("mock/other".to_owned());
    assert_ne!(digest(&spec), before);
}

#[test]
fn a_part_of_a_millionth_counts_as_one() {
    assert_eq!(micros(0), 0);
    assert_eq!(micros(1), 1);
    assert_eq!(micros(1_000_000), 1);
    assert_eq!(micros(1_000_001), 2);
}

/// Put `records` after what the stored session has.
fn write(root: &Path, records: &[Value]) {
    let log = root.join(format!("home/.servo/sessions/{STORED}/events.jsonl"));
    let mut file = std::fs::File::options()
        .append(true)
        .open(log)
        .expect("a log");
    for record in records {
        writeln!(file, "{record}").expect("written");
    }
}

fn record(seq: u32, kind: &str, more: &Value) -> Value {
    let mut record = json!({"seq": seq, "ts": "2026-12-25T10:00:00.000Z", "type": kind});
    let more = more.as_object().expect("an object").clone();
    record.as_object_mut().expect("an object").extend(more);
    record
}

fn stands(root: &Path) -> RunStatus {
    let home = root.join("home/.servo");
    status(&home, &SessionId::new(STORED), None).expect("it is there")
}

/// The records of a run after its first turn, which failed at its limit of cost.
fn limited() -> Vec<Value> {
    let by = json!({"turn_id": "turn_1", "reason": "stopped", "stopped_by":
        {"plugin": "core.run", "kind": "limit", "reason": "cost limit reached"}});
    vec![
        record(5, "run.started", &json!({"limits": {}})),
        record(6, "run.ended", &by),
    ]
}

#[test]
fn a_run_is_over_with_its_record_and_without_one_its_host_says_how_it_stands() {
    let test = "automation::host::tests::\
        a_run_is_over_with_its_record_and_without_one_its_host_says_how_it_stands";
    in_throwaway_home(test, &[], |root| {
        store_session(root, STORED, "/elsewhere");
        let turn = record(5, "turn.started", &json!({"turn_id": "turn_2"}));
        write(root, &[turn]);
        // Nothing has it, and it is in the middle of a turn.
        let RunState::Failed(Some(why)) = stands(root).state else {
            panic!("it failed: {:?}", stands(root).state);
        };
        assert!(!why.is_empty());

        let files = HostFiles::new(&root.join("home/.servo"));
        for (state, stand, glance) in [
            (HostState::Working, RunState::Working, RunGlance::Working),
            (HostState::NeedsYou, RunState::NeedsYou, RunGlance::NeedsYou),
        ] {
            let record = crate::sessions::running::tests::host(STORED, state);
            let file = files.publish(&record).expect("published");
            assert_eq!(stands(root).state, stand);
            assert!(!stands(root).busy, "it is the run that works");
            assert_eq!(Runs.glance(&SessionId::new(STORED)), glance);
            drop(file);
        }
        assert_eq!(Runs.glance(&SessionId::new(STORED)), RunGlance::Over);
    });
}

/// Something it left there, such as a job that ends, can make its session go on.
#[test]
fn a_run_that_is_over_is_busy_while_its_session_goes_on_unseen() {
    let test = "automation::host::tests::\
        a_run_that_is_over_is_busy_while_its_session_goes_on_unseen";
    in_throwaway_home(test, &[], |root| {
        store_session(root, STORED, "/elsewhere");
        write(root, &limited());
        let stopped = RunState::Stopped(Some("cost limit reached".to_owned()));
        assert_eq!(stands(root).state, stopped);
        assert!(!stands(root).busy);

        let files = HostFiles::new(&root.join("home/.servo"));
        let mut host = crate::sessions::running::tests::host(STORED, HostState::Working);
        let file = files.publish(&host).expect("published");
        assert_eq!(stands(root).state, stopped);
        assert!(stands(root).busy);
        drop(file);

        host.surfaces = 1;
        let file = files.publish(&host).expect("published");
        assert!(!stands(root).busy, "the owner looks at it");
        drop(file);

        host.surfaces = 0;
        let _file = files.publish(&host).expect("published");
        let text = json!({"msg_id": "msg_2", "content": [{"type": "text", "text": "go on"}]});
        write(root, &[record(7, "user.message", &text)]);
        assert!(!stands(root).busy, "the owner went on with it");
        assert_eq!(stands(root).state, stopped);
    });
}

/// The session has runs and turns of its own before and after it.
#[test]
fn a_run_that_began_with_a_message_is_read_from_there() {
    let test = "automation::host::tests::a_run_that_began_with_a_message_is_read_from_there";
    in_throwaway_home(test, &[], |root| {
        let id = SessionId::new(STORED);
        assert_eq!(Runs.glance(&id), RunGlance::Gone);
        store_session(root, STORED, "/elsewhere");
        write(root, &limited());
        let run = |seq, turn: &str, more: Value| {
            let ended = json!({"turn_id": turn, "reason": "completed"});
            let mut records = vec![
                record(seq, "run.started", &json!({"limits": {}})),
                record(seq + 1, "turn.started", &json!({ "turn_id": turn })),
                record(seq + 2, "turn.finished", &ended),
            ];
            if more["ends"] == true {
                records.push(record(seq + 3, "run.ended", &ended));
            }
            records
        };
        write(root, &run(7, "turn_2", json!({"ends": true})));
        write(root, &run(11, "turn_3", json!({})));
        let home = root.join("home/.servo");
        let of = |turn: &str| {
            let status = status(&home, &id, Some(&TurnId::new(turn)));
            status.expect("it is there").state
        };
        assert_eq!(of("turn_2"), RunState::Completed(None));
        let limit = RunState::Stopped(Some("cost limit reached".to_owned()));
        assert_eq!(stands(root).state, limit);
        // It has not ended, and nothing has its session.
        assert!(
            matches!(of("turn_3"), RunState::Failed(_)),
            "{:?}",
            of("turn_3")
        );
        // The log does not have it yet, or never got it.
        assert!(
            matches!(of("turn_4"), RunState::Failed(_)),
            "{:?}",
            of("turn_4")
        );
    });
}

#[test]
fn a_run_in_a_session_that_is_there_has_its_model_title_and_folder() {
    let test = "automation::host::tests::\
        a_run_in_a_session_that_is_there_has_its_model_title_and_folder";
    crate::host::tests::at_home(test, |root| async move {
        let project = root.join("project");
        let of = |cwd: &Path| {
            let request = RunRequest::new(cwd).with_model(Some("mock/other".to_owned()));
            request.with_session(Some(SessionId::new(STORED)))
        };
        let error = Runs.outlook(&of(&project)).await.expect_err("it is gone");
        assert!(error.to_string().contains(STORED), "{error}");
        store_session(&root, STORED, &project.to_string_lossy());
        let outlook = Runs.outlook(&of(&project)).await.expect("it could start");
        assert_eq!(outlook.model, "mock/scenario");
        assert_eq!(outlook.title.as_deref(), Some("tidy the shed"));

        // The owner approved the folder that the file names, and no other.
        let error = Runs.outlook(&of(&root)).await.expect_err("it is elsewhere");
        assert!(error.to_string().contains("works in"), "{error}");
    });
}

#[test]
fn what_a_run_would_come_to_follows_the_config_and_the_project() {
    let test = "automation::host::tests::\
        what_a_run_would_come_to_follows_the_config_and_the_project";
    crate::host::tests::at_home(test, |root| async move {
        let request = RunRequest::new(root.join("project"));
        // The owner's default mode is `auto`, which no run gets without its file saying so.
        let outlook = Runs.outlook(&request).await.expect("it could start");
        assert_eq!(outlook.permissions, PermissionMode::Manual);
        let everything = request.clone().with_permissions(Some(PermissionMode::All));
        let outlook = Runs.outlook(&everything).await.expect("it could start");
        assert_eq!(outlook.permissions, PermissionMode::All);
        assert_eq!(outlook.model, "mock/scenario");
        assert!(!outlook.priced);
        assert_eq!(outlook.agent_sha256, None);

        let auto = request.clone().with_permissions(Some(PermissionMode::Auto));
        let outlook = Runs.outlook(&auto).await.expect("it could start");
        assert_eq!(outlook.permissions, PermissionMode::Auto);
        assert!(outlook.reviewer.is_some());
        assert!(!outlook.small_model.is_empty());

        let nobody = request.clone().with_agent(Some("nobody".to_owned()));
        let error = Runs.outlook(&nobody).await.expect_err("there is none");
        assert!(error.to_string().contains("nobody"), "{error}");

        // A project may be stricter, and what it needs trust for is refused without it.
        let config = root.join("project/.servo.json");
        std::fs::write(&config, r#"{"permissions": {"mode": "manual"}}"#).expect("written");
        let outlook = Runs.outlook(&everything).await.expect("it could start");
        assert_eq!(outlook.permissions, PermissionMode::Manual);
        let hooks = r#"{"hooks": {"handlers": [{"event": "tool_before", "type": "command",
            "command": "/bin/true"}]}}"#;
        std::fs::write(&config, hooks).expect("written");
        let error = Runs.outlook(&request).await.expect_err("it is not trusted");
        assert!(error.to_string().contains("trust"), "{error}");
    });
}
