//! What file rules add to starting a command: `/usr/bin/true` under the macOS
//! executor with none and with fifty. The target is in `spec/tech/permissions.md`
//! under Performance targets.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use servo_agent_plugin_sandbox::{PLUGIN_ID, sandbox_plugin};
use servo_agent_plugin_sdk::{
    Executor, ExecutorContext, FileRule, PathGlob, PermissionAccess, PermissionVerdict,
    PluginConfig, Registry, SpawnSpec,
};

/// Fifty entries of the shapes an owner writes, split between both kinds of
/// access and both verdicts.
fn fifty() -> Vec<FileRule> {
    let globs = (0..50).map(|n| match n % 5 {
        0 => format!("**/*.kind{n}"),
        1 => format!("migrations/area{n}/**"),
        2 => format!("db/part{n}/**/*.sql"),
        3 => format!("**/secrets{n}/*.pem"),
        _ => format!("~/private/notes{n}"),
    });
    globs
        .enumerate()
        .map(|(n, glob)| {
            FileRule::new(
                PathGlob::parse(&glob).expect("a glob"),
                [PermissionAccess::Read, PermissionAccess::Write][n % 2],
                [PermissionVerdict::Ask, PermissionVerdict::Deny][n / 2 % 2],
            )
        })
        .collect()
}

fn write(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, text).expect("file");
}

/// A linked worktree under `root`, whose commands write in the most places.
fn worktree(root: &Path) -> PathBuf {
    let git = root.join("main/.git");
    let own = git.join("worktrees/agent");
    let tree = root.join("main/.claude/worktrees/agent");
    write(git.join("HEAD"), "ref: refs/heads/main\n");
    write(own.join("commondir"), "../..\n");
    write(own.join("gitdir"), &format!("{}/.git\n", tree.display()));
    write(tree.join(".git"), &format!("gitdir: {}\n", own.display()));
    tree
}

fn executor(root: &Path, workspace: &Path, rules: Vec<FileRule>) -> Option<Arc<dyn Executor>> {
    let runtime = tokio::runtime::Builder::new_current_thread().build().ok()?;
    let mut registry = Registry::new(PLUGIN_ID);
    runtime
        .block_on(sandbox_plugin().register(&mut registry, &PluginConfig::default()))
        .expect("registers");
    let contributions = registry.into_contributions();
    let factory = contributions.executors().first()?.item();
    // Everywhere but macOS there is nothing to measure.
    factory.availability().ok()?;
    let home = root.join("home");
    let session = home.join(".servo/sessions/01ARZ3NDEKTSV4RRFFQ69G5FAV");
    std::fs::create_dir_all(session.join("tmp")).expect("folder");
    let context = ExecutorContext::new(
        workspace,
        Some(home.clone()),
        Some(home.join(".servo")),
        None,
        session.join("tmp"),
    )
    .with_session_dir(Some(session))
    .with_file_rules(rules);
    Some(factory.create(&context).expect("an executor"))
}

fn start(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let dir = tempfile::tempdir().expect("a folder");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    let checkout = root.join("checkout");
    write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n");
    let worktree = worktree(&root);
    let mut group = c.benchmark_group("start_a_command");
    group.sample_size(50);
    for (place, workspace) in [("checkout", &checkout), ("worktree", &worktree)] {
        for (name, rules) in [("no_file_rules", Vec::new()), ("fifty_file_rules", fifty())] {
            let Some(executor) = executor(&root, workspace, rules) else {
                return;
            };
            group.bench_function(format!("{place}/{name}"), |b| {
                b.iter(|| {
                    runtime.block_on(async {
                        let spec = SpawnSpec::new("/usr/bin/true", workspace);
                        let mut child = executor.spawn(spec).expect("spawns");
                        assert!(child.wait().await.expect("ends").success());
                    });
                });
            });
        }
    }
    group.finish();
}

criterion_group!(benches, start);
criterion_main!(benches);
