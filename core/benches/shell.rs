//! What running a command costs before the command does anything, in a clean shell
//! and in a named one. The targets are in `spec/tech/quality.md` under Performance
//! targets.

use std::sync::Arc;

use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};
use servo_agent_core::{LocalExecutor, Shell, ShellCall, ShellSettings, ShellState};
use tokio_util::sync::CancellationToken;

async fn run(shell: &Shell, command: &str, named: Option<&ShellState>) -> Option<ShellState> {
    let mut call = ShellCall::new("call_1", command);
    call.named = named;
    let outcome = shell
        .run(call, &CancellationToken::new())
        .await
        .expect("the command runs");
    assert!(outcome.status.success(), "{}", outcome.output);
    outcome.state.transpose().expect("a named shell reports")
}

fn shell(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mut settings = ShellSettings::new(scratch.path());
    settings.temp_dir = Some(scratch.path().to_path_buf());
    // As many variables as a developer's terminal has.
    let env = (0..60).map(|index| {
        (
            format!("SETTING_{index}"),
            "a value of some length".repeat(3),
        )
    });
    let path = ("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, env.chain([path]));
    let activate = "export VIRTUAL_ENV=/work/.venv PATH=/work/.venv/bin:$PATH";
    let state = runtime
        .block_on(run(&shell, activate, Some(&ShellState::default())))
        .expect("a state");

    let mut group = c.benchmark_group("shell");
    group.sampling_mode(SamplingMode::Flat);
    group.bench_function("clean", |b| {
        b.iter(|| runtime.block_on(run(&shell, "true", None)));
    });
    group.bench_function("named", |b| {
        b.iter(|| runtime.block_on(run(&shell, "true", Some(&state))));
    });
    group.finish();
}

criterion_group!(benches, shell);
criterion_main!(benches);
