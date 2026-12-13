//! Loop benchmarks. Targets and the scenarios worth measuring are in
//! `spec/tech/quality.md` under Performance targets; each bench is added alongside
//! the code it measures.
//!
//! The single bench below only proves the harness is wired up.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};

fn harness_is_wired(c: &mut Criterion) {
    let mut group = c.benchmark_group("loop");
    group.bench_function("scaffold", |b| b.iter(|| black_box(0u64)));
    group.finish();
}

criterion_group!(benches, harness_is_wired);
criterion_main!(benches);
