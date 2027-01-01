use super::*;

#[test]
fn a_new_spec_is_empty_and_has_no_writable_stdin() {
    let spec = SpawnSpec::new("bash", "/tmp");
    assert_eq!(spec.program, "bash");
    assert_eq!(spec.cwd, PathBuf::from("/tmp"));
    assert!(spec.args.is_empty());
    assert!(spec.env.is_empty());
    assert_eq!(spec.stdin, Stdin::Null);
    assert_eq!(Stdin::default(), Stdin::Null);
}

#[tokio::test]
async fn an_executor_with_nothing_to_prepare_is_ready_at_once() {
    struct Plain;
    impl Executor for Plain {
        fn id(&self) -> &str {
            "plain"
        }
        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(false, "plain")
        }
        fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
            Err(crate::Error::Process("nothing to spawn".to_owned()))
        }
    }

    Plain.prepare().await;
}

#[test]
fn signals_are_named_the_way_a_transcript_names_them() {
    assert_eq!(Signal::Int.name(), "INT");
    assert_eq!(Signal::Term.name(), "TERM");
    assert_eq!(Signal::Kill.name(), "KILL");
}

#[test]
fn success_is_only_a_zero_exit_code() {
    let exited = |code| ExitStatus {
        code: Some(code),
        signal: None,
    };
    assert!(exited(0).success());
    assert!(!exited(1).success());
    assert!(!exited(128 + 9).success());
    let killed = ExitStatus {
        code: None,
        signal: Some(9),
    };
    assert!(!killed.success());
    assert_eq!(killed.code_or_signal(), 128 + 9);
}

#[test]
fn info_carries_the_one_line_summary() {
    let info = ExecutorInfo::new(false, "no sandbox");
    assert!(!info.sandboxed);
    assert_eq!(info.summary, "no sandbox");
}

#[test]
fn both_traits_are_usable_as_trait_objects() {
    fn executor(_: &dyn Executor) {}
    fn child(_: Box<dyn ExecChild>) {}
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn Executor>();
    let _: [fn(&dyn Executor); 1] = [executor];
    let _: [fn(Box<dyn ExecChild>); 1] = [child];
}

#[test]
fn the_default_posture_reports_open_network_and_hosted_boundary_for_confined_executors() {
    struct Inert;
    impl Executor for Inert {
        fn id(&self) -> &str {
            "inert"
        }
        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(true, "inert")
        }
        fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
            Err(crate::Error::Process("nothing to spawn".to_owned()))
        }
    }
    let posture = Inert.posture();
    assert_eq!(posture.executor, "inert");
    assert!(posture.sandboxed);
    assert_eq!(posture.summary, "inert");
    assert_eq!(posture.network.mode, crate::NetworkMode::Open);
    assert!(posture.network.allow.is_empty());
    assert!(posture.network.deny.is_empty());
    assert!(posture.egress_broker.is_none());
    assert!(posture.hosted_boundary_outside_containment);

    struct Unconfined;
    impl Executor for Unconfined {
        fn id(&self) -> &str {
            "unconfined"
        }
        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(false, "no sandbox")
        }
        fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
            Err(crate::Error::Process("nothing to spawn".to_owned()))
        }
    }
    let posture = Unconfined.posture();
    assert!(!posture.sandboxed);
    assert!(!posture.hosted_boundary_outside_containment);
}

#[test]
fn a_record_and_a_reap_are_inert_unless_an_executor_implements_them() {
    // The defaults are the whole story for a sandbox whose children die with
    // the harness: nothing recorded, nothing to reconcile, and a record left by
    // some other executor is left for that one.
    struct Inert;
    impl Executor for Inert {
        fn id(&self) -> &str {
            "inert"
        }
        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(true, "inert")
        }
        fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
            Err(crate::Error::Process("nothing to spawn".to_owned()))
        }
    }
    let dir = std::env::temp_dir().join(format!("servo-guard-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let guard = dir.join("one.guard");
    std::fs::write(&guard, b"another executor\n").unwrap();

    assert_eq!(Inert.reap(&guard).unwrap(), Reaped::Gone);
    assert_eq!(std::fs::read(&guard).unwrap(), b"another executor\n");
    std::fs::remove_dir_all(&dir).unwrap();
}
