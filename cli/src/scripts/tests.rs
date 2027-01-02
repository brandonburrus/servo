use std::collections::BTreeMap;

use super::{Script, list};

fn scripts(files: &[(&str, &str)]) -> Vec<Script> {
    let all: BTreeMap<&str, &str> = files.iter().copied().collect();
    let names: Vec<String> = all.keys().map(|name| (*name).to_owned()).collect();
    list(&names, &|path| all.get(path).map(|text| (*text).to_owned()))
}

/// Each script of one file as `name | command | what it does`.
fn of(file: &str, text: &str) -> Vec<String> {
    with(file, text, &[])
}

fn with(file: &str, text: &str, others: &[&str]) -> Vec<String> {
    let mut files = vec![(file, text)];
    files.extend(others.iter().map(|other| (*other, "")));
    let all = scripts(&files).into_iter();
    all.map(|it| format!("{} | {} | {}", it.name, it.command, it.does))
        .collect()
}

#[test]
fn a_package_runs_with_the_program_that_locked_it() {
    let text = r#"{"scripts": {"build": "vite build", "prebuild": "tsc", "prepare": "husky", "a b": "x"}}"#;
    assert_eq!(
        of("package.json", text),
        [
            "build | npm run build | vite build",
            "prepare | npm run prepare | husky",
            "a b | npm run 'a b' | x",
        ]
    );
    for (lock, program) in [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lock", "bun"),
        ("package-lock.json", "npm"),
    ] {
        let all = scripts(&[
            ("web/package.json", r#"{"scripts": {"dev": "vite"}}"#),
            (lock, ""),
        ]);
        assert_eq!(all[0].command, format!("{program} run dev"));
        assert_eq!(all[0].folder, "web");
    }
    let named = r#"{"packageManager": "yarn@4.1.0", "scripts": {"dev": "vite"}}"#;
    let all = with("package.json", named, &["pnpm-lock.yaml"]);
    assert_eq!(all, ["dev | yarn run dev | vite"]);
}

#[test]
fn a_deno_task_is_listed() {
    let text = r#"{
        // started by hand
        "tasks": {"dev": "deno run -A main.ts", "ci": {"description": "All checks", "command": "deno lint"}},
    }"#;
    assert_eq!(
        of("deno.jsonc", text),
        [
            "ci | deno task ci | All checks",
            "dev | deno task dev | deno run -A main.ts",
        ]
    );
}

#[test]
fn a_taskfile_keeps_its_own_tasks_to_itself() {
    let text = "
version: '3'
tasks:
  default: task --list
  'test:load':
    desc: Load the server
    cmds: [k6 run load.js]
  lint:
    cmds:
      - cargo fmt
      - cmd: cargo clippy
      - task: default
  hidden: {internal: true, cmds: [x]}
  'start:*': {cmds: [x]}
";
    assert_eq!(
        of("Taskfile.yml", text),
        [
            "default | task default | task --list",
            "test:load | task test:load | Load the server",
            "lint | task lint | cargo fmt && cargo clippy && default",
        ]
    );
}

#[test]
fn a_makefile_lists_what_it_names() {
    let text = "
CC := gcc
OUT = dist
.PHONY: build clean dist/app
define HELP
usage: nothing
endef
build: $(OUT)/app ## Build it all
# Take it away
clean:
\trm -rf dist
test lint: build
\t@cargo test
dist/app: src/main.c
\tcc
src/gen.c: x
%.o: %.c
\tcc
$(OUT)/x: y
all: build \\
  other: z
debug: CFLAGS = -g
";
    assert_eq!(
        of("Makefile", text),
        [
            "build | make build | Build it all",
            "clean | make clean | Take it away",
            "test | make test | cargo test",
            "lint | make lint | cargo test",
            "dist/app | make dist/app | cc",
            "all | make all | build",
        ]
    );
}

#[test]
fn a_justfile_lists_what_runs_without_more() {
    let text = "
set shell := ['bash', '-c']
port := '80'
alias b := build
# Build it
build target='all: of it' *flags:
    cargo build
@serve: build
    @cargo run
[private]
secret:
    x
_own:
    x
deploy where:
    x
[group('ci')]
[doc('Check it all')]
check:
    x
";
    assert_eq!(
        of("justfile", text),
        [
            "build | just build | Build it",
            "serve | just serve | cargo run",
            "check | just check | Check it all",
        ]
    );
}

#[test]
fn mise_has_tasks_in_its_config_and_in_files() {
    let all = scripts(&[
        (
            "mise.toml",
            "[tasks]\nbuild = 'cargo build'\n[tasks.ci]\nrun = ['a', 'b']\n[tasks.own]\nhide = true\nrun = 'x'\n",
        ),
        (
            "mise-tasks/db/reset",
            "#!/bin/sh\n#MISE description=\"Empty it\"\n",
        ),
        ("mise-tasks/db/_default", "#!/bin/sh\n"),
        ("mise-tasks/quiet", "#!/bin/sh\n# [MISE] hide=true\n"),
        ("mise-tasks/README.md", "# Tasks"),
    ]);
    let all: Vec<_> = all
        .iter()
        .map(|it| [it.command.as_str(), &it.does])
        .collect();
    assert_eq!(
        all,
        [
            ["mise run build", "cargo build"],
            ["mise run ci", "a && b"],
            ["mise run db", "mise-tasks/db/_default"],
            ["mise run db:reset", "Empty it"],
        ]
    );
}

#[test]
fn a_pyproject_has_the_tasks_of_each_program() {
    let text = "
[tool.poe.tasks]
test = 'pytest'
_own = 'x'
ship = {sequence = ['test', {cmd = 'twine'}], help = 'Ship it'}
[tool.pdm.scripts]
_.env_file = '.env'
start = 'flask run'
all = {composite = ['lint', 'test']}
[tool.hatch.envs.default.scripts]
test = 'pytest -q'
[tool.hatch.envs.docs.scripts]
serve = ['mkdocs build', 'mkdocs serve']
[tool.taskipy.tasks]
lint = {cmd = 'ruff check', help = 'Look for faults'}
[tool.pixi.tasks]
run = {cmd = 'python main.py', depends-on = ['x']}
[tool.pixi.feature.gpu.tasks]
train = 'python train.py'
";
    assert_eq!(
        with("pyproject.toml", text, &["uv.lock"]),
        [
            "ship | uv run poe ship | Ship it",
            "test | uv run poe test | pytest",
            "all | pdm run all | lint && test",
            "start | pdm run start | flask run",
            // Two have this name, so the second has what runs it.
            "hatch run test | hatch run test | pytest -q",
            "docs:serve | hatch run docs:serve | mkdocs build && mkdocs serve",
            "lint | uv run task lint | Look for faults",
            "run | pixi run run | python main.py",
            "train | pixi run train | python train.py",
        ]
    );
    assert_eq!(
        of("pixi.toml", "[tasks]\n_a = 'x'\nb = 'y'\n"),
        ["b | pixi run b | y"]
    );
}

#[test]
fn composer_keeps_what_it_runs_itself() {
    let text = r#"{
        "scripts": {"post-install-cmd": "x", "test": ["@lint", "phpunit"], "lint": "phpcs"},
        "scripts-descriptions": {"lint": "Look for faults"}
    }"#;
    assert_eq!(
        of("composer.json", text),
        [
            "test | composer run test | @lint && phpunit",
            "lint | composer run lint | Look for faults",
        ]
    );
}

#[test]
fn cargo_has_aliases_and_cargo_make_has_tasks() {
    let all = scripts(&[(
        "api/.cargo/config.toml",
        "[alias]\nt = 'test --all'\nx = ['run', '-p', 'xtask']\n",
    )]);
    assert_eq!(all[0].command, "cargo t");
    assert_eq!(all[1].does, "cargo run -p xtask");
    assert_eq!(all[0].folder, "api");
    let text = "[tasks.a]\ndescription = 'Do it'\n[tasks.b]\nprivate = true\n[tasks.c]\nscript = ['x', 'y']\n";
    assert_eq!(
        of("Makefile.toml", text),
        ["a | cargo make a | Do it", "c | cargo make c | x && y"]
    );
}

#[test]
fn a_procfile_says_what_it_runs() {
    let text = "# web: no\nweb: bin/rails s -p 3000\n\njs: yarn build --watch\n";
    assert_eq!(
        of("Procfile.dev", text),
        [
            "web | bin/rails s -p 3000 | bin/rails s -p 3000",
            "js | yarn build --watch | yarn build --watch",
        ]
    );
}

#[test]
fn what_other_apps_run_is_listed() {
    let text =
        "scripts:\n  - name: Run docs\n    command: npm run dev\n    triggers: [session.create]\n";
    assert_eq!(
        of(".github/github-app.yml", text),
        ["Run docs | npm run dev | npm run dev"]
    );
    let text = "[scripts]\nsetup = 'x'\n[scripts.run.web]\ncommand = 'vite'\n[scripts.run.port]\ncommand = 'vite -p $CONDUCTOR_PORT'\n[scripts.run.old]\nhide = true\ncommand = 'x'\n";
    assert_eq!(of(".conductor/settings.toml", text), ["web | vite | vite"]);
    assert_eq!(
        of("conductor.json", r#"{"scripts": {"run": "make dev"}}"#),
        ["run | make dev | make dev"]
    );
    let text = "version = 1\n[setup]\nscript = 'npm i'\n[[actions]]\nname = 'Tests'\nicon = 'test'\ncommand = '''\nnpm run lint\nnpm test\n'''\n[[actions]]\nname = 'Win'\nplatform = 'windows'\ncommand = 'x'\n";
    assert_eq!(
        of(".codex/environments/environment.toml", text),
        ["Tests | npm run lint\nnpm test | npm run lint"]
    );
}

#[test]
fn a_task_of_an_editor_runs_when_it_needs_no_editor() {
    let text = r#"{"version": "2.0.0", "tasks": [
        {"label": "Serve", "type": "shell", "command": "${workspaceFolder}/bin/serve", "args": ["--name", "my app"],
         "options": {"cwd": "${workspaceFolder}/web/app", "env": {"PORT": "80 80"}}},
        {"label": "This file", "type": "shell", "command": "cat ${file}"},
        {"label": "Packed", "type": "npm", "script": "build"},
        {"label": "Both", "dependsOn": ["Serve"]},
        {"label": "Out", "command": "ls", "options": {"cwd": "../other"}},
    ]}"#;
    let all = scripts(&[(".vscode/tasks.json", text)]);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].name, "Serve");
    assert_eq!(
        all[0].command,
        "PORT='80 80' ../../bin/serve --name 'my app'"
    );
    assert_eq!(all[0].does, all[0].command);
    assert_eq!(all[0].folder, "web/app");

    let text = r#"[
        {"label": "Two", "command": "cd web && make", "env": {"A": "b c"}},
        {"label": "Turned", "command": "make \u202e x"},
    ]"#;
    let all = scripts(&[(".zed/tasks.json", text)]);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].command, "env A='b c' sh -c 'cd web && make'");

    let text = r#"[
        {"label": "Check", "command": "cargo check", "args": ["--all"], "cwd": "$ZED_WORKTREE_ROOT/core"},
        {"label": "Row", "command": "echo $ZED_ROW"},
    ]"#;
    let all = scripts(&[("sub/.zed/tasks.json", text)]);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].command, "cargo check --all");
    assert_eq!(all[0].folder, "sub/core");
}

#[test]
fn files_near_the_top_come_first_and_one_of_a_kind_counts() {
    let package = r#"{"scripts": {"dev": "x"}}"#;
    let all = scripts(&[
        ("a/b/package.json", package),
        ("package.json", package),
        ("z/package.json", package),
        (".servo/scripts.json", r#"{"scripts": {"Mine": "ls"}}"#),
        ("Makefile", "two:\n"),
        ("GNUmakefile", "one:\n"),
        ("xMakefile", "three:\n"),
        ("broken/package.json", "{"),
    ]);
    let all: Vec<_> = all.iter().map(|it| it.file.as_str()).collect();
    assert_eq!(
        all,
        [
            ".servo/scripts.json",
            "package.json",
            "GNUmakefile",
            "z/package.json",
            "a/b/package.json"
        ]
    );
}

#[test]
fn a_name_can_do_nothing_of_its_own() {
    let text = r#"{"scripts": {"a'; rm -rf x\\": "1", "--flag": "2", "a\nb": "3", "\u001b[2J": "4", "$(x)": "5"}}"#;
    let all = of("package.json", text);
    assert_eq!(
        all,
        [
            r"a'; rm -rf x\ | npm run 'a'\''; rm -rf x'\\'' | 1",
            "$(x) | npm run '$(x)' | 5",
        ]
    );
    // Nor can a command have keys in it.
    assert!(of("Procfile", "web: a\u{1b}[201~b\n").is_empty());
}
