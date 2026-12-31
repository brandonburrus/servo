use std::os::unix::fs::PermissionsExt as _;

use servo_agent_sdk::ChildSpawnSpec;

use super::*;

fn script(folder: &Path, name: &str, text: &str, mode: u32) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

#[test]
fn a_program_is_the_first_one_that_can_run_in_an_absolute_folder() {
    let dir = tempfile::tempdir().unwrap();
    let folders = ["a", "b"].map(|name| dir.path().join(name));
    for folder in &folders {
        std::fs::create_dir(folder).unwrap();
    }
    script(&folders[0], "claude", "", 0o644);
    let wanted = script(&folders[1], "claude", "", 0o755);
    let path = format!("bin:{}:{}", folders[0].display(), folders[1].display());

    let found = |program| on_path(Some(&path), program);
    assert_eq!(found(AgentProgram::ClaudeCode), Some(wanted));
    assert_eq!(found(AgentProgram::Codex), None);
    assert_eq!(on_path(None, AgentProgram::ClaudeCode), None);
}

#[test]
fn what_the_user_said_of_a_program_counts_for_its_project() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let grants = ProgramGrants::at(dir.path());
    grants
        .allow(&project, AgentProgram::Codex, ProgramPlace::Folder)
        .unwrap();
    let host = HostContext::new()
        .with_servo_home(dir.path())
        .with_project(&project, true);
    let found = found(None, &host);
    let codex = found.get(AgentProgram::Codex).unwrap();
    assert_eq!(codex.allowed, Some(ProgramPlace::Folder));
    assert_eq!(found.get(AgentProgram::ClaudeCode).unwrap().allowed, None);
}

#[test]
fn a_program_is_asked_with_its_own_environment_alone() {
    let dir = tempfile::tempdir().unwrap();
    let text = "echo \"$1 $KEPT $HOME\"; echo more >&2; exit 2";
    let program = script(dir.path(), "claude", text, 0o755);
    let env = [("KEPT".to_owned(), "yes".to_owned())];
    let (ended_well, said) = run(&program, &["--version"], &env).unwrap();
    assert!(!ended_well);
    assert!(said.contains("--version yes \n"), "{said}");
    assert!(said.contains("more"), "{said}");
    assert!(run(&dir.path().join("none"), &[], &env).is_err());
}

#[test]
fn a_program_is_told_where_the_instructions_are_and_not_what_they_say() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("inner");
    std::fs::create_dir(&inner).unwrap();
    let recorded = ChildSpawnSpec::new("look");
    assert!(!about(&recorded, &inner, Some(dir.path())).contains("were not loaded"));

    std::fs::write(dir.path().join("AGENTS.md"), "Use tabs.").unwrap();
    std::fs::write(inner.join("CLAUDE.md"), "Use spaces.").unwrap();
    let told = about(&recorded, &inner, Some(dir.path()));
    let files = format!(
        "{}, {}",
        dir.path().join("AGENTS.md").display(),
        inner.join("CLAUDE.md").display()
    );
    assert!(told.ends_with(&files), "{told}");
    assert!(!told.contains("Use "), "{told}");
}
