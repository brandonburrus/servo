use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::{
    Error, ExecChild, Executor, ExecutorInfo, FileRule, PathGlob, PermissionAccess,
    PermissionVerdict, Result, SpawnSpec,
};

use super::Following;

/// Says which files it guards when something is started through it.
struct Guarding(Vec<String>);

impl Executor for Guarding {
    fn id(&self) -> &str {
        "guarding"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "guards")
    }

    fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        Err(Error::Invalid(format!("guarding {}", self.0.join(" "))))
    }
}

fn guarding(rules: &[FileRule]) -> Arc<dyn Executor> {
    Arc::new(Guarding(
        rules
            .iter()
            .map(|rule| rule.pattern.as_str().to_owned())
            .collect(),
    ))
}

fn deny(glob: &str) -> FileRule {
    FileRule::new(
        PathGlob::parse(glob).expect("a glob"),
        PermissionAccess::Read,
        PermissionVerdict::Deny,
    )
}

/// What the owner's config says, which a reload changes.
type Config = Arc<Mutex<Result<Vec<FileRule>>>>;

/// An executor over `config` that cannot be made while an entry is called
/// `unkept`, and how many were made after the first.
fn following(config: &Config) -> (Following, Arc<Mutex<usize>>) {
    let made = Arc::new(Mutex::new(0));
    let (count, read) = (Arc::clone(&made), Arc::clone(config));
    let executor = Following::new(
        Vec::new(),
        guarding(&[]),
        Arc::new(move || match &*read.lock().expect("config") {
            Ok(rules) => Ok(rules.clone()),
            Err(error) => Err(Error::Invalid(error.to_string())),
        }),
        Box::new(move |rules| {
            if rules.iter().any(|rule| rule.pattern.as_str() == "unkept") {
                return Err(Error::Invalid("no profile holds that".to_owned()));
            }
            *count.lock().expect("count") += 1;
            Ok(guarding(&rules))
        }),
    );
    (executor, made)
}

/// What starting a command does, the way every caller does it.
async fn start(executor: &Following) -> String {
    executor.prepare().await;
    let spec = SpawnSpec::new("true", ".");
    let said = executor
        .spawn(spec)
        .err()
        .expect("the fake refuses")
        .to_string();
    said.trim_start_matches("Invalid: ").to_owned()
}

#[tokio::test]
async fn a_changed_entry_is_guarded_from_the_next_command() {
    let config: Config = Arc::new(Mutex::new(Ok(Vec::new())));
    let (executor, made) = following(&config);
    assert_eq!(start(&executor).await, "guarding ");
    assert_eq!(*made.lock().expect("count"), 0, "nothing changed");

    *config.lock().expect("config") = Ok(vec![deny("secrets/**")]);
    assert_eq!(start(&executor).await, "guarding secrets/**");
    assert_eq!(start(&executor).await, "guarding secrets/**");
    assert_eq!(*made.lock().expect("count"), 1, "made once for a change");

    *config.lock().expect("config") = Ok(Vec::new());
    assert_eq!(start(&executor).await, "guarding ");
}

#[tokio::test]
async fn nothing_starts_while_the_entries_cannot_be_kept() {
    let config: Config = Arc::new(Mutex::new(Ok(Vec::new())));
    let (executor, _) = following(&config);

    for unreadable in [
        Ok(vec![deny("unkept")]),
        Err(Error::Invalid("the folder has no name".to_owned())),
    ] {
        *config.lock().expect("config") = unreadable;
        let refused = start(&executor).await;
        assert!(refused.contains("cannot be kept"), "{refused}");
    }

    *config.lock().expect("config") = Ok(vec![deny("secrets/**")]);
    assert_eq!(start(&executor).await, "guarding secrets/**");
}
