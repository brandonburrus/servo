use super::*;
use servo_agent_plugin_sdk::ProcessExecutor;
use std::sync::Mutex;

/// Says it is a sandbox, and keeps what each spawn was told of the network.
struct Told(ProcessExecutor, Arc<Mutex<Vec<bool>>>);

impl Executor for Told {
    fn id(&self) -> &str {
        self.0.id()
    }

    fn info(&self) -> ExecutorInfo {
        self.0.info()
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        self.1.lock().expect("told").push(spec.offline);
        Err(servo_agent_plugin_sdk::Error::Invalid("a test".to_owned()))
    }
}

#[test]
fn commands_are_offline_only_while_the_run_is_at_work_and_the_posture_says_so() {
    for sandboxed in [true, false] {
        let told = Arc::default();
        let inner = ProcessExecutor::new("test", ExecutorInfo::new(sandboxed, "test"));
        let offline = Arc::new(AtomicBool::new(false));
        let inner = Told(inner, Arc::clone(&told));
        let executor = Offline::new(Arc::new(inner), Arc::clone(&offline));
        let spawn = || {
            let _ = executor.spawn(SpawnSpec::new("true", "/"));
        };
        spawn();
        assert_eq!(executor.posture().network.mode, NetworkMode::Open);
        offline.store(true, Ordering::SeqCst);
        spawn();
        // Where nothing confines a command, the posture does not claim that something does.
        let expected = match sandboxed {
            true => NetworkMode::Off,
            false => NetworkMode::Open,
        };
        assert_eq!(executor.posture().network.mode, expected);
        offline.store(false, Ordering::SeqCst);
        spawn();
        assert_eq!(*told.lock().expect("told"), [false, true, false]);
    }
}
