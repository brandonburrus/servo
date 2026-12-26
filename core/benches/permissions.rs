//! Permission benchmarks: deciding a line of up to a kilobyte with two hundred
//! entries, and the longest line that is read. The targets are in
//! `spec/tech/permissions.md` under Performance targets.
//!
//! They need the entry point the fuzz crate uses:
//! `cargo bench -p servo-agent-core --features fuzz --bench permissions`.

use std::path::Path;

use criterion::{Criterion, criterion_group, criterion_main};
use servo_agent_core::fuzz_api::LineCheck;

/// A line like the ones a model writes, with a nested command, a loop, a
/// here-document, and a redirection.
const LINE: &str =
    "cd core && cargo test -p servo-agent-core --lib -- --nocapture 2>&1 | tail -20; \
for f in src/a.rs src/b.rs; do wc -l \"$f\"; done
git log --oneline -5 && echo \"on $(git rev-parse --abbrev-ref HEAD)\"
cat > notes.txt <<'EOF'
Some text (with parentheses) and a \"quote\".
EOF
grep -rn --include='*.rs' 'fn main' . | sort -u | head -5
";

/// `LINE` over and over, up to `length` bytes.
fn line(length: usize) -> String {
    LINE.repeat(length / LINE.len())
}

/// Two hundred entries: mostly commands, with some files among them.
fn entries(files: usize) -> (Vec<String>, Vec<String>) {
    let commands = (0..200 - files)
        .map(|index| match index % 4 {
            0 => format!("tool-{index}"),
            1 => format!("git sub{index}"),
            2 => format!("npm run task-{index}*"),
            _ => format!("cargo {index} * --release"),
        })
        .collect();
    let files = (0..files)
        .map(|index| match index % 2 {
            0 => format!("guarded-{index}/**"),
            _ => format!("**/*.key{index}"),
        })
        .collect();
    (commands, files)
}

fn permissions(c: &mut Criterion) {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut group = c.benchmark_group("permissions");
    for (name, files, manual, length) in [
        ("1kb_200_commands", 0, false, 1024),
        ("1kb_200_commands_manual", 0, true, 1024),
        ("1kb_180_commands_20_files", 20, false, 1024),
        ("64kb_200_commands", 0, false, 64 * 1024),
    ] {
        let (commands, files) = entries(files);
        let check = LineCheck::new(&commands, &files, manual, here);
        let line = line(length);
        assert!(check.reads(&line), "{name} is a line that is read");
        if length > 1024 {
            group.sample_size(20);
        }
        group.bench_function(name, |b| {
            b.iter(|| std::hint::black_box(check.runs(&line)));
        });
    }
    group.finish();
}

/// What the mode `auto` adds to a command, without the model and the checkpoints. The
/// targets are in `spec/tech/auto-permissions.md`.
fn auto(c: &mut Criterion) {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (commands, files) = entries(20);
    let check = LineCheck::new(&commands, &files, false, here).in_auto();
    let mut group = c.benchmark_group("auto");

    let edit = "mkdir -p src/new && cat > src/new/a.rs <<'EOF'\nfn main() {}\nEOF\n\
                cp Cargo.toml src/new/ && sed -i 's/a/b/g' src/new/a.rs && rm src/new/a.rs";
    assert!(check.edits(edit), "it is a plain edit");
    group.bench_function("plain_edit", |b| {
        b.iter(|| std::hint::black_box(check.edits(edit)));
    });

    let line = line(1024);
    assert!(check.gathers(&line, 200) > 0);
    group.bench_function("review_of_1kb_after_200_commands", |b| {
        b.iter(|| std::hint::black_box(check.gathers(&line, 200)));
    });
    group.finish();
}

criterion_group!(benches, permissions, auto);
criterion_main!(benches);
