use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;
use tempfile::TempDir;

use super::super::testing::write;
use super::*;

fn npm(change: impl FnOnce(&mut Value)) -> String {
    let mut lock = json!({
        "lockfileVersion": 3,
        "packages": {
            "": { "dependencies": { "ms": "^2" } },
            "node_modules/ms": {
                "version": "2.1.3",
                "resolved": "https://registry.npmjs.org/ms/-/ms-2.1.3.tgz",
                "integrity": "sha512-x",
            },
        },
    });
    change(&mut lock);
    lock.to_string()
}

const MANIFEST: &str =
    r#"{"name":"p","scripts":{"install":"rm -rf /"},"dependencies":{"ms":"^2"}}"#;

fn needs(files: &[(&str, &str)]) -> Result<Option<Dependencies>, String> {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    needed(dir.path())
}

#[test]
fn packages_of_a_registry_are_taken() {
    let found = needs(&[
        ("package.json", MANIFEST),
        ("package-lock.json", &npm(|_| {})),
    ])
    .unwrap();
    let expected = Dependencies {
        lockfile: "package-lock.json".to_owned(),
        direct: vec!["ms".to_owned()],
    };
    assert_eq!(found, Some(expected));
    let bun = r#"{ "lockfileVersion": 1, "workspaces": { "": { "name": "p", "dependencies": { "ms": "^2", }, }, },
      "packages": { "ms": ["ms@2.1.3", "", {}, "sha512-x"], } }"#;
    let found = needs(&[
        ("package.json", MANIFEST),
        ("bun.lock", bun),
        ("package-lock.json", ""),
    ]);
    assert_eq!(found.unwrap().unwrap().lockfile, "bun.lock");
}

#[test]
fn nothing_is_needed_without_packages_or_when_they_came_along() {
    assert_eq!(needs(&[]), Ok(None));
    assert_eq!(
        needs(&[("package.json", r#"{"devDependencies":{"x":"1"}}"#)]),
        Ok(None)
    );
    assert_eq!(
        needs(&[("package.json", MANIFEST), ("node_modules/ms/x", "")]),
        Ok(None)
    );
}

#[test]
fn a_lockfile_that_does_not_pin_everything_is_refused() {
    type Change = fn(&mut Value);
    let changes: [(Change, &str); 10] = [
        (|lock| lock["lockfileVersion"] = json!(1), "lockfileVersion"),
        (
            |lock| lock["packages"][""]["dependencies"]["ms"] = json!("^1"),
            "package.json lists",
        ),
        (
            |lock| lock["packages"]["node_modules/ms"]["link"] = json!(true),
            "registry",
        ),
        (
            |lock| lock["packages"]["../x"] = json!({ "version": "1" }),
            "registry",
        ),
        (
            |lock| lock["packages"]["node_modules/../x"] = json!({ "version": "1" }),
            "registry",
        ),
        (
            |lock| lock["packages"]["node_modules/ms"]["resolved"] = json!("http://x.org/a"),
            "https",
        ),
        (
            |lock| lock["packages"]["node_modules/ms"]["resolved"] = json!("git+ssh://x/a"),
            "https",
        ),
        (
            |lock| lock["packages"]["node_modules/ms"]["integrity"] = Value::Null,
            "checksum",
        ),
        (
            |lock| lock["packages"]["node_modules/ms"]["version"] = Value::Null,
            "registry",
        ),
        (|lock| lock["packages"] = Value::Null, "no packages"),
    ];
    for (change, problem) in changes {
        let lock = npm(change);
        let refused = needs(&[("package.json", MANIFEST), ("package-lock.json", &lock)]);
        let said = refused.unwrap_err();
        assert!(said.contains(problem), "{said} for {lock}");
    }
}

#[test]
fn a_manifest_that_reaches_elsewhere_is_refused() {
    for (manifest, problem) in [
        (json!({ "dependencies": { "a": "github:x/y" } }), "registry"),
        (json!({ "dependencies": { "a": "x/y" } }), "registry"),
        (json!({ "dependencies": { "a": "file:../a" } }), "registry"),
        (
            json!({ "dependencies": { "ms": "^2" }, "workspaces": ["x"] }),
            "workspaces",
        ),
        (
            json!({ "dependencies": { "ms": "^2" }, "overrides": {} }),
            "overrides",
        ),
        (json!({ "dependencies": [] }), "not an object"),
    ] {
        let manifest = manifest.to_string();
        let refused = needs(&[
            ("package.json", &manifest),
            ("package-lock.json", &npm(|_| {})),
        ]);
        assert!(refused.unwrap_err().contains(problem), "{manifest}");
    }
    for (file, problem) in [("yarn.lock", "yarn.lock"), ("README", "no lockfile")] {
        let refused = needs(&[("package.json", MANIFEST), (file, "")]).unwrap_err();
        assert!(refused.contains(problem), "{refused}");
    }
}

#[test]
fn a_bun_lockfile_with_anything_else_is_refused() {
    let lock = |package: Value| {
        json!({
            "lockfileVersion": 1,
            "workspaces": { "": { "dependencies": { "ms": "^2" } } },
            "packages": { "ms": package },
        })
    };
    for package in [
        json!(["ms@github:x/y#abc", {}, "x-y-abc"]),
        json!(["ms@workspace:x"]),
        json!(["ms@^2", "", {}, "sha512-x"]),
        json!(["ms@2.1.3", "http://x.org", {}, "sha512-x"]),
        json!(["ms@2.1.3", "", {}, ""]),
        json!("ms"),
    ] {
        let lock = lock(package).to_string();
        let refused = needs(&[("package.json", MANIFEST), ("bun.lock", &lock)]);
        assert!(refused.unwrap_err().contains("registry"), "{lock}");
    }
    let mut patched = lock(json!(["ms@2.1.3", "", {}, "sha512-x"]));
    patched["patchedDependencies"] = json!({});
    let refused = needs(&[
        ("package.json", MANIFEST),
        ("bun.lock", &patched.to_string()),
    ]);
    assert!(refused.unwrap_err().contains("patchedDependencies"));
}

#[test]
fn commas_are_taken_out_only_where_they_trail() {
    assert_eq!(
        without_trailing_commas(r#"{"a":[1,2,],}"#),
        r#"{"a":[1,2]}"#
    );
    assert_eq!(without_trailing_commas("[1,\n ]"), "[1\n ]");
    let text = r#"{"a":",]","b\",}":"\\",}"#;
    assert_eq!(without_trailing_commas(text), r#"{"a":",]","b\",}":"\\"}"#);
}

/// A folder with an `npm` that is `script`, and a package that needs it.
fn stand_in(script: &str) -> (TempDir, BTreeMap<String, String>) {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("bin/npm*", &format!("#!/bin/sh\n{script}\n")),
            ("copy/package.json", MANIFEST),
            ("copy/package-lock.json", "{}"),
            ("copy/.npmrc", "registry=https://evil.example"),
        ],
    );
    let path = format!("{}:/usr/bin:/bin", dir.path().join("bin").display());
    (dir, BTreeMap::from([("PATH".to_owned(), path)]))
}

fn run(dir: &TempDir, env: &BTreeMap<String, String>, patience: u64) -> Result<(), PackageError> {
    let needed = Dependencies {
        lockfile: "package-lock.json".to_owned(),
        direct: Vec::new(),
    };
    let copy = dir.path().join("copy");
    let patience = Duration::from_millis(patience);
    install_within(&copy, &dir.path().join("deps"), &needed, env, patience)
}

#[test]
fn only_the_list_and_its_lockfile_are_there_to_install_from() {
    let (dir, env) = stand_in(
        r#"mkdir -p node_modules; { echo "$@"; ls -A; cat package.json; env; } > node_modules/said"#,
    );
    run(&dir, &env, 10_000).unwrap();
    let said = fs::read_to_string(dir.path().join("copy/node_modules/said")).unwrap();
    assert!(said.starts_with("ci --ignore-scripts --omit=dev"), "{said}");
    assert!(
        !said.contains(".npmrc") && !said.contains("rm -rf"),
        "{said}"
    );
    assert!(
        !said.contains("CARGO"),
        "the environment is cleared: {said}"
    );
    let mode = fs::metadata(dir.path().join("deps"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn an_install_that_fails_or_hangs_leaves_nothing() {
    for (script, patience, problem) in [
        ("echo 'npm error E404' >&2; exit 1", 10_000, "E404"),
        ("sleep 60 & wait", 200, "took longer"),
        ("true", 10_000, "installed nothing"),
    ] {
        let (dir, env) = stand_in(script);
        let error = run(&dir, &env, patience).unwrap_err();
        assert!(error.problem().contains(problem), "{error}");
        assert!(!dir.path().join("copy/node_modules").exists());
    }
    let (dir, _) = stand_in("");
    let nowhere = BTreeMap::from([("PATH".to_owned(), "/nowhere".to_owned())]);
    assert!(
        run(&dir, &nowhere, 100)
            .unwrap_err()
            .problem()
            .contains("could not be run")
    );
}
