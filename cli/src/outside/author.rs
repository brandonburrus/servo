//! `servo plugin new` and `servo plugin check`, for whoever writes a plugin.

use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use servo_agent_core::packages::{Harness, plugin_id};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::packages::PackageHarness;
use servo_agent_plugin_sdk::protocol::plugins::Adds;

use super::Held;
use super::folder::{Folder, PACKAGE_MOST};
use crate::args::Fail;
use crate::out::{Out, unwritten};
use crate::{packages, plugins};

const PLUGIN: &str = include_str!("../../assets/plugin-new/plugin.ts");

/// `servo plugin new <name>`.
pub(crate) fn new(name: &str) -> Result<u8, Fail> {
    let cwd = std::env::current_dir();
    let cwd = cwd.map_err(|error| Fail::new(error.to_string(), "run it in another folder"))?;
    new_in(&cwd, name, &mut Out::stdout())
}

fn new_in(cwd: &Path, name: &str, out: &mut dyn Write) -> Result<u8, Fail> {
    let is_name = name
        .bytes()
        .all(|it| it.is_ascii_lowercase() || it.is_ascii_digit() || it == b'-');
    let id = plugin_id(name).filter(|_| is_name).ok_or_else(|| {
        Fail::new(
            format!("{name:?} is no name for a plugin"),
            "use 2 to 32 lower-case letters, digits, and hyphens, and start with a letter",
        )
    })?;
    if plugins::is_builtin(&id) {
        return Err(Fail::new(
            format!("{name} is the name of a plugin that is part of Servo"),
            "give it another name",
        ));
    }
    let folder = cwd.join(name);
    let fails = |error: std::io::Error| {
        Fail::new(
            format!("{} could not be written: {error}", folder.display()),
            "give it another name, or run it in another folder",
        )
    };
    // One that is there is somebody's work.
    fs::create_dir(&folder).map_err(fails)?;
    let package = json!({
        "name": name,
        "version": "0.1.0",
        "description": "Counts words",
        "type": "module",
        "main": "plugin.ts",
        "servo": {
            "adds": { "tools": [name] },
            "uses": [],
        },
    });
    for (file, text) in [
        ("package.json", pretty(&package)),
        ("plugin.ts", PLUGIN.replace("count-words", name)),
        (".gitignore", "node_modules/\n".to_owned()),
    ] {
        files::replace(&folder.join(file), text.as_bytes()).map_err(fails)?;
    }
    // So that an editor knows its types at once.
    Folder::read(&folder)?.supply_sdk().map_err(fails)?;
    writeln!(
        out,
        "Made ./{name}. Start Servo with it: servo --plugin ./{name}"
    )
    .map_err(unwritten)?;
    Ok(0)
}

fn pretty(value: &Value) -> String {
    format!("{value:#}\n")
}

/// `servo plugin check <folder>`.
pub(crate) fn check(folder: &Path, write: bool) -> Result<u8, Fail> {
    check_in(folder, write, &mut Out::stdout())
}

fn check_in(path: &Path, write: bool, out: &mut dyn Write) -> Result<u8, Fail> {
    let folder = Folder::read(path)?;
    let root = folder.path.clone();
    let file = root.join("package.json");
    let odd = |why: String| Fail::new(format!("{}: {why}", file.display()), "correct it first");
    let manifest: Option<Map<String, Value>> =
        files::read_json(&file, PACKAGE_MOST).map_err(|error| odd(error.to_string()))?;
    let harness = Harness::read(&root, manifest.as_ref()).map_err(odd)?;

    let held = Arc::new(Held::of(folder.unheld()));
    let started = held.start(&root, 0);
    let started = started
        .map_err(|error| Fail::new(error.message(), "correct the plugin, and check it again"))?;
    let adds = started.joined.adds();
    drop(started);

    let shown = PackageHarness::new(packages::line(&harness), adds.clone(), &harness.uses);
    let mut text = format!(
        "{} {}\n",
        held.folder.id.replace('_', "-"),
        held.folder.version
    );
    for (heading, lines) in [
        ("It runs:", vec![shown.line.clone()]),
        ("What it can do in your sessions:", packages::powers(&shown)),
        ("What it adds:", packages::adds(&shown, None)),
    ] {
        packages::section(&mut text, heading, &lines);
    }
    text.push('\n');
    let is_said = harness.adds.as_ref() == Some(&adds);
    let code = if is_said {
        text.push_str("Its package.json says all of this\n");
        0
    } else if write {
        let text_of = with_adds(manifest.unwrap_or_default(), &adds).map_err(odd)?;
        files::replace(&file, text_of.as_bytes()).map_err(|error| odd(error.to_string()))?;
        text.push_str("Wrote what it adds into its package.json\n");
        0
    } else {
        let new = match &harness.adds {
            Some(said) => adds.beyond(said),
            None => None,
        };
        let _ = match new {
            Some(new) => writeln!(text, "Its package.json does not say that it adds {new}"),
            None if harness.adds.is_some() => {
                writeln!(text, "Its package.json says more than it adds")
            }
            None => writeln!(text, "Its package.json does not say what it adds"),
        };
        text.push_str(
            "To write it there, pass --write. Without it, nobody can install the plugin\n",
        );
        1
    };
    write!(out, "{text}").map_err(unwritten)?;
    Ok(code)
}

/// `manifest` with `adds` in it, and everything else as it was.
fn with_adds(mut manifest: Map<String, Value>, adds: &Adds) -> Result<String, String> {
    let servo = manifest.entry("servo").or_insert_with(|| json!({}));
    let servo = servo.as_object_mut().ok_or("servo is no object")?;
    servo.insert("adds".to_owned(), json!(adds));
    servo.entry("uses").or_insert_with(|| json!([]));
    Ok(pretty(&Value::Object(manifest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_plugin_says_what_it_adds() {
        let temp = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        assert_eq!(new_in(temp.path(), "word-tools", &mut out).unwrap(), 0);
        let folder = temp.path().join("word-tools");
        let said = String::from_utf8(out).unwrap();
        assert!(said.ends_with("servo --plugin ./word-tools\n"), "{said}");
        assert!(
            folder
                .join("node_modules/servo-agent-plugin-sdk/index.d.ts")
                .is_file()
        );
        let code = fs::read_to_string(folder.join("plugin.ts")).unwrap();
        assert!(
            code.contains("defineTool<{ file: string }>(\"word-tools\""),
            "{code}"
        );
        for taken in ["word-tools", "auto-merge", "Word", "x"] {
            assert!(
                new_in(temp.path(), taken, &mut Vec::new()).is_err(),
                "{taken}"
            );
        }
    }

    #[test]
    fn a_check_says_what_is_missing_and_writes_it() {
        let temp = tempfile::tempdir().unwrap();
        let script = r#"echo '{"id": 1, "method": "join", "params": {"protocol": 1,
          "tools": [{"name": "go", "about": "x"}], "hooks": ["tool_before"]}}' | tr -d '\n'; echo; cat"#;
        let package = |adds: Value| {
            let mut servo = json!({ "command": ["sh", "./run.sh"], "env": ["KEY"] });
            if !adds.is_null() {
                servo["adds"] = adds;
            }
            pretty(&json!({ "servo": servo, "name": "go-go", "private": true }))
        };
        fs::write(temp.path().join("run.sh"), script).unwrap();
        let file = temp.path().join("package.json");
        let check = |write| {
            let mut out = Vec::new();
            let code = check_in(temp.path(), write, &mut out).unwrap();
            (code, String::from_utf8(out).unwrap())
        };
        fs::write(&file, package(Value::Null)).unwrap();
        let (code, said) = check(false);
        assert_eq!(code, 1);
        assert!(
            said.contains("does not say what it adds\nTo write it"),
            "{said}"
        );
        assert!(said.contains("For the model: go\n"), "{said}");
        fs::write(&file, package(json!({ "tools": ["go"] }))).unwrap();
        let (_, said) = check(false);
        assert!(
            said.contains("does not say that it adds the hook tool_before"),
            "{said}"
        );
        fs::write(
            &file,
            package(json!({ "tools": ["go", "on"], "hooks": ["tool_before"] })),
        )
        .unwrap();
        assert!(check(false).1.contains("says more than it adds"));
        assert_eq!(check(true).0, 0);
        let written: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({
                "servo": {
                    "command": ["sh", "./run.sh"], "env": ["KEY"],
                    "adds": { "tools": ["go"], "hooks": ["tool_before"] }, "uses": [],
                },
                "name": "go-go", "private": true,
            })
        );
        assert!(check(false).1.contains("says all of this"));
    }
}
