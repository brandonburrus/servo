# Results of the benchmark

One entry for each series, newest first. [What is measured](../spec/tech/quality.md#testing-strategy) says what starts a
new series. The evals of Servo's own changes are not here.

## 2026-12-31: Servo 0.30.0 and OpenCode 1.19.6, not finished

`deepseek-v4.1-flash` on Terminal-Bench 4.1, from [this run](https://github.com/brandonburrus/servo/actions/runs/52871393987)
of commit `8a18801d`. It stopped at its limit of 10% of a month with 58 of 102 attempts, so each agent did each task once
to three times.

**Too few attempts to say which one is better.** Servo cost more on small tasks, and the same on large ones.

| On the 16 tasks that both ran | OpenCode | Servo |
| --- | --- | --- |
| Passed attempts | 11 of 30 | 10 of 27 |
| Score, each task counted once | 44 | 49 |
| Cost of all 16 tasks | $1.99 | $2.44 |
| Minutes for all 16 tasks | 270 | 327 |

| Passed attempts, and cost each | OpenCode | Servo |
| --- | --- | --- |
| `bun-sourcemap-leak` | 0 of 3, $0.016 | 0 of 3, $0.022 |
| `cumulative-layout-shift` | 1 of 1, $0.115 | - |
| `data-anonymization` | 0 of 2, $0.064 | 0 of 2, $0.072 |
| `html-js-filter` | 0 of 2, $0.036 | 0 of 2, $0.087 |
| `interleaved-vigenere` | 1 of 2, $0.325 | 1 of 2, $0.332 |
| `kv-live-surgery` | 1 of 1, $0.243 | 0 of 1, $0.292 |
| `mvcc-lsm-compaction` | 2 of 3, $0.009 | 1 of 3, $0.014 |
| `nextjs-performance` | 0 of 1, $0.041 | 0 of 1, $0.045 |
| `ontology-kg-querying` | 0 of 2, $0.066 | 0 of 2, $0.097 |
| `photonic-waveguide-routing` | 0 of 2, $0.024 | 2 of 2, $0.248 |
| `react-lead-form` | 2 of 2, $0.040 | 1 of 1, $0.076 |
| `rs-archive-clone` | 1 of 1, $0.388 | 1 of 1, $0.459 |
| `session-window-debug` | 1 of 3, $0.030 | 0 of 3, $0.060 |
| `telecom-entity-resolution` | 1 of 1, $0.462 | 1 of 1, $0.301 |
| `vba-userform-port` | 0 of 2, $0.085 | 1 of 1, $0.144 |
| `vf2-speedup-networkx` | 1 of 2, $0.132 | 1 of 1, $0.141 |
| `wal-recovery-ordering` | 1 of 1, $0.029 | 1 of 1, $0.045 |

- **Small tasks,** the ten that cost OpenCode less than $0.10, except `photonic-waveguide-routing`: Servo cost 57% more on a
  typical one. On the five larger ones the two cost the same.
- **`photonic-waveguide-routing`:** OpenCode ended both attempts at its limit of 32,000 tokens for one reply. Servo has no
  such limit, passed twice, and cost ten times as much.
- **`cumulative-layout-shift`** brings skills, which the benchmark could not give to Servo yet, so it has no result of Servo.
- **An outage** of `deepseek-v4.1-flash-fast` began during the run. That is another model, and no attempt recorded an error of
  the provider.
