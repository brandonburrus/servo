use std::os::unix::fs::PermissionsExt as _;

use servo_agent_plugin_sdk::ChildSpawnSpec;

use super::*;

fn script(folder: &Path, name: &str, text: &str, mode: u32) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

#[test]
fn a_program_is_the_first_one_that_can_run_and_that_no_command_could_write() {
    let dir = tempfile::tempdir().unwrap();
    let [project, a, b] = ["project", "a", "b"].map(|name| dir.path().join(name));
    for folder in [&project, &a, &b] {
        std::fs::create_dir(folder).unwrap();
    }
    script(&project, "claude", "", 0o755);
    script(&a, "claude", "", 0o644);
    let wanted = script(&b, "claude", "", 0o755);
    let path = [&project, &a, &b].map(|folder| folder.display().to_string());
    let path = format!("bin:{}", path.join(":"));

    let host = HostContext::new().with_cwd(&project);
    let found = found(Some(&path), &host);
    let path_of = |program| found.get(program).unwrap().path.clone();
    assert_eq!(path_of(AgentProgram::ClaudeCode), Some(wanted));
    assert_eq!(path_of(AgentProgram::Codex), None);
    assert_eq!(on_path(None, AgentProgram::ClaudeCode, &project), None);

    let env = [("PATH", path.as_str()), ("HOME", "/home")];
    let env = env.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let env = with_search_path(env.into(), &project);
    assert_eq!(env["PATH"], format!("{}:{}", a.display(), b.display()));
    assert_eq!(env["HOME"], "/home");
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

#[test]
fn a_program_says_its_version_and_who_is_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let asked = |text: &str| {
        let path = script(dir.path(), "claude", text, 0o755);
        let settings = PluginConfig::default();
        let program = AgentProgram::ClaudeCode;
        let program = servo_agent_plugin_agents::program(&settings, program, Some(path)).unwrap();
        ask(&program, &[])
    };
    let version = "case $1 in --version) echo 2.1.400 ;; *)";
    let found = asked(&format!("{version} echo '{{\"loggedIn\": true}}' ;; esac")).unwrap();
    assert_eq!((found.version.as_str(), found.on_plan), ("2.1.400", false));
    let refused = asked(&format!("{version} exit 1 ;; esac")).unwrap_err();
    assert!(refused.to_string().contains("not signed in"), "{refused}");
}

#[test]
fn a_socket_that_is_not_there_is_not_joined() {
    assert_eq!(join(None), ExitCode::FAILURE);
    assert_eq!(join(Some("/nowhere/at/all".into())), ExitCode::FAILURE);
}
