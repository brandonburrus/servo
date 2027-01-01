use super::*;

use crate::NetworkMode;

#[test]
fn posture_from_executor_preserves_the_executors_own_report() {
    use crate::executor::{Executor, ExecutorInfo, SpawnSpec};
    struct Fake;
    impl Executor for Fake {
        fn id(&self) -> &str {
            "fake"
        }
        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(true, "fake summary")
        }
        fn spawn(&self, _: SpawnSpec) -> crate::Result<Box<dyn crate::executor::ExecChild>> {
            Err(crate::Error::Process("unused".to_owned()))
        }
        fn posture(&self) -> SandboxPosture {
            SandboxPosture::new(
                String::new(),
                false,
                false,
                String::new(),
                Some(PathBuf::from("/work")),
                vec![PathBuf::from("/work/tmp")],
                vec![PathBuf::from("/home/me/.ssh")],
                NetworkPolicy::default(),
                None,
                false,
                0,
            )
        }
    }
    let posture = posture_of(&Fake, true);
    assert_eq!(posture.executor, "fake");
    assert!(posture.available);
    assert!(posture.sandboxed);
    assert_eq!(posture.summary, "fake summary");
    assert_eq!(posture.workspace, Some(PathBuf::from("/work")));
    assert_eq!(posture.writable_paths, vec![PathBuf::from("/work/tmp")]);
    assert_eq!(
        posture.protected_paths,
        vec![PathBuf::from("/home/me/.ssh")]
    );
    assert_eq!(posture.network.mode, NetworkMode::Off);
    assert!(posture.egress_broker.is_none());
    assert!(!posture.hosted_boundary_outside_containment);
}

#[test]
fn the_web_interface_keeps_the_ports_it_was_at() {
    let home = tempfile::tempdir().expect("a folder");
    assert_eq!(web_ports(None), [DEFAULT_WEB_PORT]);
    assert_eq!(web_ports(Some(home.path())), [DEFAULT_WEB_PORT]);
    let folder = home.path().join(WEB_DIR);
    std::fs::create_dir(&folder).expect("made");
    std::fs::write(folder.join(WEB_PORTS_FILE), "[7612, 5470]").expect("written");
    assert_eq!(web_ports(Some(home.path())), [DEFAULT_WEB_PORT, 7612]);
}

#[test]
fn a_job_listens_on_no_port_that_it_could_not_be_allowed() {
    let web = [DEFAULT_WEB_PORT, 7612];
    let said = |ports: &[u16]| check_listen(ports, &web).map_err(|error| error.to_string());
    assert_eq!(said(&[8000, 8001, 8002, 8003]), Ok(()));
    for (ports, why) in [
        (&[8000, 8000][..], "port 8000 was named twice"),
        (&[0], "a job may not listen on port 0"),
        (
            &[80],
            "port 80 is below 1024, which a job may not listen on",
        ),
        (
            &[7612],
            "port 7612 is Servo's own, which a job may not listen on",
        ),
        (
            &[8000, 8001, 8002, 8003, 8004],
            "a job may listen on at most 4 ports",
        ),
    ] {
        let refused = said(ports).expect_err("refused");
        assert!(refused.ends_with(why), "{refused}");
    }
}

#[test]
fn what_steers_git_is_known_by_where_it_is() {
    let is = |path: &str| steers_git(Path::new(path));
    for path in [
        ".git/config",
        "a/.git/config.worktree",
        "tools/x.git/hooks/pre-commit",
        ".git/modules/a/config",
        ".git/modules/a/b/hooks",
        ".git/worktrees/one/config.worktree",
    ] {
        assert!(is(path), "{path}");
    }
    for path in [
        "config",
        ".git",
        "tools/x.git/sub/config",
        ".git/refs/heads/config",
        ".git/worktrees/config",
        "x.github/config",
    ] {
        assert!(!is(path), "{path}");
    }
}
