---
type: Technical Spec
title: Usage records
description: "The records that bring /usage closer to a provider's bill: side questions, titles, and requests that were cut off, the price of one-hour cache writes, and what stays when a session is deleted."
tags: [spec, tech, sessions, budgeting, providers]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# Usage records

**Status**: The owner asked for it on 2026-12-27. All of it is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F188`, `F189`) · **Decisions**: [ADR-0115](../adr/0115-every-request-leaves-a-usage-record.md), [ADR-0116](../adr/0116-usage-outlives-its-session.md)

Someone who uses one provider only through Servo should find about the same cost in `/usage` as on the provider's bill.
So every request leaves a record, and the record outlives its session.

This page owns what is recorded for each request. [Agent visibility](visibility.md#usage) owns the screens that show it, and
[config](config.md) how a price is found.

## Which requests are counted

| Request | How it is counted |
|---|---|
| A turn's, an agent's, or a fork's own | Tokens, cost, and one request, however many tries it takes |
| A compaction summary | Tokens and cost of every try, and one request when it finishes |
| A permission review | Tokens and cost of every try, and no request |
| A `/btw` question | Tokens and cost, and no request |
| A session's title | Tokens and cost, and no request |
| One that was cut off: interrupted, failed after it began, or tried again | [An estimate](#requests-that-were-cut-off) |
| `servo provider test --probe` | [An estimate](#what-is-kept), in no session and no project |
| All those of a deleted session, or of a `--no-session` run | As before the deletion, from [what is kept](#usage-that-outlives-its-session) |
| The list of a provider's models | Not counted, because it is not billed |

"No request" means that `requests` leaves it out, in reports and in limits, as for a [review](auto-permissions.md#cost). That
number measures the working model, and a run with `--max-requests 1` must not be used up by its own title. Tokens and cost
always count, toward limits too. `counts_as_request` in the SDK is the one rule, for the live count of the session's tree, the
count after a resume, and the reports. A try that was cut off is never a request of its own: a turn's
tries are one, and a summary is one when it finishes.

## Side questions and titles

Both are recorded as [`model.side_request`](protocols.md), with the purpose `btw` or `title`. The message of a
[handoff](handoff.md#writing-the-message) is a side question to them all, with the purpose `handoff`. A question that [another session asks](session-messages.md#asking)
has the purpose `ask`. It is recorded in the session that asks and stops at that one's limits.

- **A side question is recorded in the session it was asked in**, one record for each request that its in-memory copy sends.
  The question and the answer stay out of the log, as does a title's prompt, and are [kept beside it](#what-they-said).
- **It counts toward the limits of that session and those above it**, but a limit does not stop it, since the owner asks it.
  The next request of the session is what the limit stops.
- **`/cost` puts it with the owner's latest message**, and a title with the first one.
- **The in-memory copy gets a link to its session**, through which its counts reach that log and account. It
  carries counts only, and does not keep the session open.
- **A session that ends** cancels a side question or a title that is still out, and records it before its log is closed.

### What they said

`/inspect` shows what a request beside the conversation was sent and what came back ([ADR-0192](../adr/0192-what-servo-asks-for-itself-is-kept.md)). The
session's folder keeps it as `requests/<req_id>.json`, for each `model.side_request`, and for each `model.unfinished` with a purpose, which has no `answer`:

| Field | What it holds |
|---|---|
| `instructions?` | The system prompt. Absent for a request that carries the conversation, a `/btw` question or a handoff |
| `input` | The messages. Of one that carries the conversation, only those after its last reply, since the log has the rest |
| `answer?` | The whole text of the answer |

- **After redaction, and for the owner only**: the folder is `0700` and each file `0600`.
- **Written before the record that names it.** One that cannot be written gives the warning `request_kept`, and the answer stands. A session that was deleted meanwhile is not made again.
- **A review keeps its own file**, [`reviews/<req_id>.json`](auto-permissions.md#records), when it was answered. An `ask` keeps none: its question and answer are with the command that asked.
- **A fork takes along** the files of the requests that its log has, and a missing one is no reason to refuse it.

`model.side_request` also has `cache_ttl?`, for [the price of a cache write](#one-hour-cache-writes).

## Requests that were cut off

A provider reports what a request used when its reply ends. A reply that is interrupted or breaks off never gets there, so
Servo has no count, and the provider may still bill it.

Whether it does differs. OpenRouter, for example,
[says](https://openrouter.ai/docs/api/reference/streaming) that cancelling stops the billing with some providers, and that others
go on and bill the whole reply. So the count is an estimate, and is shown as one.

```rust
// committed for each try that ended without the provider's count
ModelUnfinished {
    req_id: ReqId,             // of the model.request, or a side_<ulid>
    purpose: Option<String>,   // absent for a request of the conversation
    provider: String,
    model: String,
    usage: Usage,
    cache_ttl: Option<CacheTtl>,
}
```

```json
{"type":"model.unfinished","req_id":"req_01KC…","provider":"anthropic","model":"claude-opus-5-6",
 "usage":{"input_tokens":84210,"output_tokens":912,"cached_tokens":83100}}
```

**When there is one.** The request went out, and neither of these happened:

- Servo could not connect.
- The provider answered with an error before any of the reply. That is not taken as billed.

A time limit that passed, an interrupt before the first word, and a reply that broke off all leave one. So does every try that is
followed by another, one by one.

**How it is estimated:**

- **Input** is what the reply already said. The `messages` API sends its count, with cache reads and writes, when a reply
  starts, and `generate_content` can send one with any part. A `ModelDelta::Usage` passes it on before the reply ends.
- **Otherwise input is a quarter of the request's bytes**, scaled by how far that was off for the last finished reply of the same model in this
  session. Core makes this estimate for every session. The scaling is in the SDK, where the `budgeting` plugin takes it from for predictive stopping. When the last finished reply of the same model read from the cache or wrote to it, what
  that request sent counts as read from the cache, and only the rest as new.
- **Output** is a quarter of the bytes of text, thinking, and tool calls that arrived. Thinking that the provider keeps to
  itself is not seen, so this can be low.

**The estimate is the record**, and nothing corrects it later. `model.response` of an interrupted reply has no
tokens, and a reader adds the two and does not list that
reply under those that reported no tokens. A try that did get the provider's count has no `model.unfinished`, so nothing counts twice.

**Limits count it**, so a series of failing tries reaches a token or cost limit.

**A process that is killed** records nothing for a request that was out. Its resume adds an estimate of the input, from the
`body_len` of `model.request`, as it closes the turn that was left open. A deletion does the same in [what it keeps](#what-is-kept), since a
`--no-session` run is never resumed. Until one of them happens, reports miss that request.

### How it is shown

Figures include estimates and look the same. A note under the table says how much of them is estimated:

```text
14 requests were cut off. Their $0.3800 is an estimate.
```

`/cost` and `/usage` show it among their notes in `DIM`, and `servo usage` below its table. `--json` gains `estimated_requests` and
`estimated_cost_usd` beside `unpriced_requests`. `/inspect` says it at the step the try belongs to. With an unknown price the note gives only the number of requests.

## One-hour cache writes

`caching.ttl` can be `1h` on the `messages` API, and a session [can choose it](provider-apis.md#messages). Anthropic
[charges](https://docs.anthropic.com/en/docs/about-claude/pricing) twice the input price for such a write, and 1.25 times for five minutes. The models.dev
catalog has only the second.

- **A write that lasts an hour costs twice the input rate** of the tier it falls in, unless the config states
  `caching.write_per_mtok`. A stated rate is for every write. There is no other key.
- **This also holds for a stated `pricing`** without cache rates. Its five-minute writes cost the plain input rate.
- **A price remembers whether its write rate was stated**, since a stated one and the catalog's are merged.
- **The lifetime comes from the request**: `cache_ttl` on `model.request`, which logs already have. So what is stored gets the right
  price too.
- `cost_of_reply`, `Pricing::cost_of`, `Pricing::spending_of`, and the bills that core adds up for limits take the lifetime beside the
  usage, so limits, `/cost`, `/usage`, and `/inspect` agree.

## Usage that outlives its session

Deleting a session removes the conversation. What it used stays, because the bill does.

### What is kept

One line for each session in `<servo home>/usage/kept.jsonl`, mode `0600`, which only grows:

```json
{"v":1,"session":"01KCQ…","deleted":"2026-12-27","folder":"/Users/sam/code/shop-login","root":"/Users/sam/code/shop",
 "requests":[
  {"day":"2026-12-26","turn":1,"round":1,"provider":"anthropic","model":"claude-opus-5-6","usage":{"input_tokens":8120,"output_tokens":410}},
  {"day":"2026-12-26","provider":"anthropic","model":"claude-haiku-5-5","purpose":"title","usage":{"input_tokens":212,"output_tokens":9}}]}
```

- **Counts, and where they belong**: the ID, the day, the session's folder and its main checkout, and for each request its model,
  purpose, tokens, and what the provider said it charged. `cache_ttl` and `estimated` are there when they apply.
- **`turn` and `round` are numbers**, so that turns and requests come out as before the deletion. The tries of one request share a
  `round`, and one that was refused has an entry without `usage`.
- **Nothing that was said**: no title, prompt, reply, command, or file name.
- **`root` is the main checkout.** An agent whose worktree is gone gets the one of the session that started it, which has it in its log.
- **Every try has its own entry**, because a price can depend on the size of one request, and prices are applied
  [when a report is made](config.md).
- **What a fork copied is left out**, as in every report. The session it was copied from has it.
- **What belongs to no session has a line without `session`, `folder`, and `root`**: the requests of [reflection](reflection.md), with the purpose `reflection`, and a probe, with the purpose `probe`. A probe
  hangs up after the first words, so they are estimates.

### When it is written

Every way to delete a session does it: `servo session rm`, `/sessions`, the [storage limit](storage.md) with `over_limit: "delete"`,
and the end of a [`--no-session`](visibility.md#runs-that-are-not-saved) run or its cleanup after a crash.

- **Core writes it**, with the `budgeting` plugin on or off, since turning that on later cannot bring the numbers back.
- **It is written before the session's folder is moved away**, with the session's lock held. A lock of the file's own,
  `locks/usage.lock`, lets one process write at a time, because the end of a `--no-session` run takes no lock of the whole store. A crash
  between the two leaves the session and its line.
- **A session that is still stored is read from its log**, and its line is ignored. Of two lines for one session the last counts. So
  a crash at any point counts nothing twice.
- **A line that cannot be written does not stop the deletion**, since a full disk may be why the owner deletes. The same goes
  for a log that cannot be read. Servo says that the session's usage was not kept.
- A session that sent nothing leaves no line.

### How it is reported

- **All sessions** includes every line, and **this project** those whose `root`, or else `folder`, belongs to it, also when
  that folder is gone by now.
- **The first line says so**: `Usage across all 212 sessions and 38 deleted ones`, and with `--here`
  `Usage across 12 sessions and 3 deleted ones in <main checkout>`. With none deleted it has only the first number. `--json` has `scope.deleted_sessions`, and
  `UsageReport` a field `deleted`.
- **A model's own `servo usage`** counts them like the rest, with the cache figures withheld as always.
- `servo usage --session <id>` still refuses the ID of a deleted session.
- **The question before a deletion** says `Its cost stays in servo usage.`
- `servo storage` adds the file to `other`, beside the files of sessions that nothing trims. Nothing trims it either.

**To forget it**, delete the file. Servo starts a new one. `servo uninstall --data` removes it with the sessions, so `usage/` is on the
list of what that deletes. The
documentation of deletion and of `--no-session` says what stays and how to remove it.

## A session's saved usage

`servo usage` reads the log of a session that is open or has no saved usage, and a saved
summary of one that is closed, so a report does not parse every old log whole.

- **Where**: `<session>/usage.json`, mode `0600`, holding the length and modification time of
  the log it was made from and one entry per request, in the shape of [what is kept](#what-is-kept).
  It holds no cost, because prices are applied when the report is made.
- **When it is written**: whenever a session lets go of its log: when it closes (including a close
  before its first turn, after a resume added `session.resumed`), when a rename or move adds a record,
  and when a resumed ancestor closes a descendant's log; after its last record and while its lock is
  still held. The first report that reads a log with no valid summary leaves one, after the report,
  only if the session is not open and the log read without error; a write that fails is silent.
  A session whose log failed to write keeps none. A session that sent nothing saves a summary
  with no requests. A summary leaves out the estimate for a request whose process was killed,
  which reports gain only when a resume or deletion records it.
- **When it is ignored**: a file that does not parse, is not this version, or no longer matches its
  log's length or modification time is ignored and the log is read. Nothing wrong with it is
  reported: the log is the authority.
- **What it must give**: the same turns, requests, tokens, cache figures, estimated requests, and
  cost at the prices in force as reading the whole log, including for a resumed session, a fork
  (whose copied requests are skipped), and a session that was later deleted (`kept.jsonl` is made
  from the same request extraction).

## Failure modes

| Failure | What happens |
|---|---|
| `kept.jsonl` cannot be read | The report goes on without it, and names it as it does a log: `usage/kept.jsonl` in `skipped_sessions`, below the table, and in a warning |
| One line of it is broken, or from a newer Servo | It is skipped and counted in the same note |
| Two processes delete at once | The file's lock lets one write at a time |
| An older Servo deletes a session | Its usage is gone |
| An older Servo opens a session with `model.unfinished` | It refuses it as a [newer log](sessions.md), so the schema version goes up by one |

## Testing

End-to-end tests must cover every row. They are the acceptance test for `F188` and `F189`.

| Area | Cases |
|---|---|
| Side questions | One and several; during a turn; interrupted with `Ctrl+C`; the session ends while one is out; its text is in no file; a limit reached by one stops the next turn |
| Titles | Recorded; not a request, so `--max-requests 1` still answers |
| Cut off | Interrupted before the first word, while thinking, and in the text; a stream that breaks; a time limit; three tries and then a reply; a refused connection and a 429 leave nothing; each API; a failed summary and review; a token limit reached by retries; a killed process |
| One hour | The catalog's price; a stated rate; a tier; a log from before |
| Deletion | Each way to delete, with agents and a fork; a crash before and after the line; two runs that end at once; the same turns, requests, tokens, and cost before and after, with a request that took three tries; a killed run; an agent whose worktree is gone; a full disk; a broken log; a project and all sessions; the text of the session is not in the file |
| Probe | In all sessions and in no project |
| Bill | A scripted provider adds up what it sent for a session with all of the above. Finished requests match exactly |

## Decisions

| Decision | Why |
|---|---|
| Estimates are counted, not only mentioned | A missing cost reads as free. An estimate that is named does not |
| One event for every try that was cut off | An interrupt with no reply has no other record that could carry it |
| `/btw` and titles are no requests | The number and its limit are about the working model |
| Kept entries are single tries | Sums by day could not be priced by the size of a request, or again when a price changes |
| No setting for what is kept | It holds no content, and deleting one file removes it |

## Out of scope

- **What Servo is not told**: taxes, credits, a gateway's fee, and the price of a priority, flex, or batch tier.
- **OpenRouter's own cost for a request.** It could be read as [Copilot's](copilot.md#cost) is, and is worth a look later.
- **Tools that run at the provider**, such as web search. Servo turns none on.
- **Asking a provider for its bill.** That needs another key, and reports ask nobody.
- **Sessions that a Servo without this deleted.**
