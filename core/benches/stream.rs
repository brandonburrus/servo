//! Scripted-stream benchmarks: one turn answered by a provider that replies from a
//! script, so what is measured is the harness and not an endpoint. The scenarios
//! are listed in `spec/tech/quality.md` under Performance targets.

mod common;

use std::sync::Arc;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use servo_agent_core::StoredLog;
use servo_agent_plugin_sdk::SessionId;
use tokio_util::sync::CancellationToken;

use common::{Scripted, created, fanout, long_log, resumed};

fn stream(c: &mut Criterion) {
    let id = SessionId::from("01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut group = c.benchmark_group("stream");
    group.sample_size(20);
    for (name, history, deltas) in [
        ("1k_deltas", vec![created(&id)], 1_000),
        ("turn_over_10k_rows", long_log(&id), 10),
    ] {
        let log = StoredLog::new(history);
        group.bench_function(name, |b| {
            b.iter_batched_ref(
                || {
                    let provider = Arc::new(Scripted { deltas });
                    resumed(&id, &log, fanout(log.events.clone()), provider)
                },
                |session| {
                    runtime
                        .block_on(session.send("go", &CancellationToken::new()))
                        .expect("turn")
                },
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();
}

criterion_group!(benches, stream);
criterion_main!(benches);
