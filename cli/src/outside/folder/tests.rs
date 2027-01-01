use std::fs;

use super::*;

fn plugin(name: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().expect("a folder");
    let path = scratch.path().join(name);
    fs::create_dir(&path).expect("the plugin's folder");
    for (file, text) in files {
        let file = path.join(file);
        fs::create_dir_all(file.parent().expect("its folder")).expect("the folder");
        fs::write(file, text).expect("a file of it");
    }
    (scratch, path)
}

fn why(path: &Path) -> String {
    Folder::read(path)
        .expect_err("it is no plugin")
        .message()
        .to_owned()
}

#[test]
fn a_plugin_is_called_as_its_package_or_else_as_its_folder() {
    let (_scratch, path) = plugin("deploys", &[("plugin.ts", "")]);
    let bare = Folder::read(&path).expect("a plugin");
    assert_eq!(
        (bare.id.as_str(), bare.version.as_str()),
        ("deploys", "0.0.0")
    );
    assert_eq!(bare.program, HarnessProgram::Script("plugin.ts".to_owned()));

    let package = r#"{"name": "@acme/roll-outs", "version": "1.2.0", "main": "main.js"}"#;
    let (_scratch, path) = plugin("deploys", &[("package.json", package), ("main.js", "")]);
    let named = Folder::read(&path).expect("a plugin");
    assert_eq!(
        (named.id.as_str(), named.version.as_str()),
        ("roll_outs", "1.2.0")
    );
    assert_eq!(named.program, HarnessProgram::Script("main.js".to_owned()));
}

#[test]
fn what_is_no_plugin_says_why() {
    let (_scratch, path) = plugin("empty", &[]);
    assert!(why(&path).contains("it has no plugin.ts"));
    assert!(why(&path.join("nowhere")).contains("cannot be loaded"));
    let (_scratch, path) = plugin("My Plugin", &[("plugin.ts", "")]);
    assert!(why(&path).contains("is no name for a plugin"));
    let (_scratch, path) = plugin("odd", &[("package.json", r#"{"servo": {"commnd": []}}"#)]);
    assert!(why(&path).contains("commnd"));
    assert!(why(&path.join("package.json")).contains("not a folder"));
}

#[test]
fn a_program_of_its_own_gets_its_paths_and_no_secret_it_did_not_ask_for() {
    let package = r#"{"servo": {"command": ["./run", "./main.py", "-v"], "env": ["SHOP_TOKEN"]}}"#;
    let (_scratch, path) = plugin("shop", &[("package.json", package), ("run", "")]);
    let folder = Folder::read(&path).expect("a plugin");
    let command = folder.command(Path::new("/")).expect("it can start");
    assert_eq!(command.get_program(), folder.path.join("run"));
    let arguments: Vec<_> = command.get_args().collect();
    assert_eq!(
        arguments,
        [folder.path.join("main.py").as_os_str(), "-v".as_ref()]
    );
    assert!(!folder.path.join("node_modules").exists());

    let all = ["PATH", "SHOP_TOKEN", "OTHER_API_KEY", "SERVO_HOME"];
    let all = all.map(|name| (OsString::from(name), OsString::from("x")));
    let kept: Vec<_> = folder.env(all.into_iter()).into_keys().collect();
    assert_eq!(kept, ["PATH", "SHOP_TOKEN"]);
}

#[test]
fn the_sdk_is_put_there_and_one_that_was_installed_stays() {
    let (_scratch, path) = plugin("one", &[("plugin.ts", "")]);
    let folder = Folder::read(&path).expect("a plugin");
    let package = folder.path.join(OF_NODE.beside).join("package.json");
    folder.supply_sdk().expect("it is put there");
    let text = fs::read_to_string(&package).expect("the package");
    assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
    fs::write(&package, text.replace("MIT", "old")).expect("an older one");
    folder.supply_sdk().expect("it is replaced");
    assert_eq!(fs::read_to_string(&package).expect("the package"), text);

    fs::write(&package, r#"{"version": "9.0.0"}"#).expect("their own");
    folder.supply_sdk().expect("it stays");
    assert!(
        fs::read_to_string(&package)
            .expect("the package")
            .contains("9.0.0")
    );
}

#[test]
fn one_in_python_gets_its_sdk_and_no_folder_of_the_person() {
    let (_scratch, path) = plugin("one", &[("plugin.py", "")]);
    let folder = Folder::read(&path).expect("a plugin");
    assert!(folder.is_python());
    let command = folder.command(Path::new("/"));
    // Not every computer that tests has Python.
    if let Ok(command) = command {
        let mut all = command.get_envs();
        let (_, set) = all.find(|(name, _)| *name == "PYTHONPATH").expect("set");
        assert_eq!(set, Some(folder.path.as_os_str()));
    }
    folder.supply_sdk().expect("it is put there");
    let sdk = folder.path.join("servo_agent_plugin_sdk/__init__.py");
    let text = fs::read_to_string(sdk).expect("the SDK");
    assert!(text.contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn what_cargo_writes_is_no_change_and_the_program_is_one() {
    let package = r#"{"servo": {"command": ["./bin/one"]}}"#;
    let files = [
        ("package.json", package),
        ("bin/one", "ELF"),
        ("target/CACHEDIR.TAG", ""),
    ];
    let (_scratch, path) = plugin("one", &files);
    let folder = Folder::read(&path).expect("a plugin");
    let first = folder.digest();
    assert!(first.is_some());
    fs::write(path.join("target/more"), "x").expect("written");
    assert_eq!(folder.digest(), first);
    fs::write(path.join("bin/one"), "other").expect("written");
    assert_ne!(folder.digest(), first);
    fs::remove_file(path.join("bin/one")).expect("removed");
    let error = folder.command(Path::new("/")).expect_err("it is not built");
    assert!(error.message().contains("./bin/one is not there"));
}

#[test]
fn any_change_to_its_files_is_seen() {
    let (_scratch, path) = plugin("one", &[("plugin.ts", "a"), ("other.ts", "b")]);
    let folder = Folder::read(&path).expect("a plugin");
    let before = folder.digest();
    assert!(before.is_some());
    assert_eq!(folder.digest(), before);
    fs::write(path.join("other.ts"), "c").expect("a change");
    let changed = folder.digest();
    assert_ne!(changed, before);
    fs::rename(path.join("other.ts"), path.join("another.ts")).expect("a new name");
    assert_ne!(folder.digest(), changed);
}
