# Results of the benchmark

One entry for each series, newest first. [What is measured](../spec/tech/quality.md#testing-strategy) says what starts a
new series. The evals of Servo's own changes are not here.

## 2026-12-31: Servo 0.30.0 and OpenCode 1.19.6

`deepseek-v4.1-flash` on Terminal-Bench 4.1, with commit `8a18801d` of Servo, in two runs:
[the first half](https://github.com/brandonburrus/servo/actions/runs/52871393987) and
[the second](https://github.com/brandonburrus/servo/actions/runs/53006037710). 97 of 102 attempts have a result, for $13.21.

**Servo costs more, and whether it passes more can't be told.** On a typical task it cost 66% more (95% range: 44% to 93%)
and took 44% longer (26% to 64%). Its score was 8 points higher, with a range from 7 lower to 24 higher.

| All 17 tasks | OpenCode | Servo |
| --- | --- | --- |
| Passed attempts | 20 of 50 | 23 of 47 |
| Score, each task counted once | 41 | 49 |
| Cost of doing each task once | $2.03 | $2.68 |
| Minutes for each task once | 301 | 384 |

| Passed attempts, and cost each | OpenCode | Servo |
| --- | --- | --- |
| `bun-sourcemap-leak` | 0 of 3, $0.016 | 0 of 3, $0.022 |
| `cumulative-layout-shift` | 2 of 3, $0.140 | 2 of 3, $0.218 |
| `data-anonymization` | 0 of 3, $0.059 | 0 of 3, $0.088 |
| `html-js-filter` | 0 of 3, $0.032 | 0 of 3, $0.082 |
| `interleaved-vigenere` | 1 of 3, $0.369 | 2 of 3, $0.313 |
| `kv-live-surgery` | 3 of 3, $0.220 | 1 of 3, $0.283 |
| `mvcc-lsm-compaction` | 2 of 3, $0.009 | 1 of 3, $0.014 |
| `nextjs-performance` | 0 of 3, $0.027 | 0 of 1, $0.045 |
| `ontology-kg-querying` | 0 of 3, $0.065 | 0 of 3, $0.112 |
| `photonic-waveguide-routing` | 0 of 3, $0.032 | 3 of 3, $0.283 |
| `react-lead-form` | 2 of 3, $0.033 | 2 of 3, $0.069 |
| `rs-archive-clone` | 3 of 3, $0.351 | 3 of 3, $0.453 |
| `session-window-debug` | 1 of 3, $0.030 | 0 of 3, $0.060 |
| `telecom-entity-resolution` | 2 of 2, $0.418 | 2 of 2, $0.288 |
| `vba-userform-port` | 0 of 3, $0.086 | 2 of 2, $0.145 |
| `vf2-speedup-networkx` | 2 of 3, $0.117 | 2 of 3, $0.164 |
| `wal-recovery-ordering` | 2 of 3, $0.028 | 3 of 3, $0.046 |

- **`photonic-waveguide-routing`** makes much of the difference. OpenCode never passed it, and ended all three attempts at
  its limit of 32,000 tokens for one reply. Servo has no such limit, passed three times, and cost nine times as much. Without
  this task the scores are 44 and 46, and Servo costs 49% more on a typical task (28% to 73%).
- **Small tasks,** the ten others that cost OpenCode less than $0.10: Servo cost 74% more on a typical one, with nearly twice
  the requests. On the six larger ones it cost 13% more.
- **Five attempts have no result.** Three of Servo's ended with an error after the work, as `ps` was missing in the container.
  Later versions don't need it. The third attempt of each agent at `telecom-entity-resolution` did not start, since it could
  have passed the run's limit.
- **An outage** of `deepseek-v4.1-flash-fast` began during the first run. That is another model, and no attempt recorded an
  error of the provider.
