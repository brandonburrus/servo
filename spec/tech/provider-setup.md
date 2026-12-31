---
type: Technical Spec
title: Provider setup and backup models
description: "The guided setup, built-in provider presets, local server detection, key storage, the servo provider and /provider commands, the /model picker, and backup models."
tags: [spec, tech, providers, config, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Provider setup and backup models

**Status**: Approved by the owner on 2026-12-22, and built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F103`, `F127`) · **Decisions**: [ADR-0053](../adr/0053-discover-models-and-capabilities.md), [ADR-0063](../adr/0063-provider-apis-and-thinking.md)

Anyone should be able to use a model without editing a config file, and keep working when its
provider is down. This spec covers setting a provider up, choosing a model, and switching to a
backup. The [provider APIs](provider-apis.md) spec covers what goes over the wire.

The owner approved the commands, flags, config keys, key bindings, and events below.

## Presets

A preset is what Servo knows about a provider: its name, API, URL, key variables, and how to
check a key. The built-in ones ship in the binary, so setup works offline up to the first
request.

### Hosted

| Preset | API | Base URL | Key variables |
|---|---|---|---|
| `openai` | `responses` | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| `anthropic` | `messages` | `https://api.anthropic.com/v1` | `ANTHROPIC_API_KEY` |
| `google` | `interactions` | `https://generativelanguage.googleapis.com/v1` | `GEMINI_API_KEY`, `GOOGLE_API_KEY` |
| `xai` | `responses` | `https://api.x.ai/v1` | `XAI_API_KEY` |
| `deepseek` | `chat_completions` | `https://api.deepseek.com` | `DEEPSEEK_API_KEY` |
| `mistral` | `chat_completions` | `https://api.mistral.ai/v1` | `MISTRAL_API_KEY` |
| `moonshot` | `chat_completions` | `https://api.moonshot.ai/v1` | `MOONSHOT_API_KEY` |
| `zai` | `chat_completions` | `https://api.z.ai/api/paas/v4` | `ZHIPU_API_KEY` |
| `zai-coding` | `chat_completions` | `https://api.z.ai/api/coding/paas/v4` | `ZHIPU_API_KEY` |
| `minimax` | `messages` | `https://api.minimax.io/anthropic/v1` | `MINIMAX_API_KEY` |
| `groq` | `chat_completions` | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` |
| `cerebras` | `chat_completions` | `https://api.cerebras.ai/v1` | `CEREBRAS_API_KEY` |
| `openrouter` | By model | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| `vercel` | By model | `https://ai-gateway.vercel.sh/v1` | `AI_GATEWAY_API_KEY` |
| `opencode` | By model | `https://opencode.ai/inference/` with `openai/v1`, `anthropic/v1`, or `google/v1beta` | `OPENCODE_API_KEY` |
| `opencode-go` | By model | The same under `https://opencode.ai/inference/go/` | `OPENCODE_API_KEY` |
| `copilot` | `copilot` | `https://github.com`, through GitHub's own program | None: it has its own sign-in |
| `typesafe` | `systemone` | `https://api.typesafe.ai/v1` | `TYPESAFE_API_KEY` |

`zai` and `zai-coding` are two choices, "Z.ai" and "Z.ai Coding Plan", because the keys do not
work on each other's URL. `opencode` and `opencode-go`, "OpenCode" and "OpenCode Go", are two as well: the first is
billed by use and the second is the subscription. OpenCode [routes and caches](https://opencode.ai/docs/go/) by the
`x-opencode-session` header, and OpenCode Go refuses a request without it. So Servo sends both the session's ID in it, unless
`headers` sets another value. A fork sends the ID of the session its conversation began in (`forked_from.first`, else its
source), because the start of its requests is cached there. The same goes for an agent started with `--fork` (`S1029`).

**A gateway uses the API of the model's maker**, so a model keeps its own thinking and
caching: Claude models use `messages`, GPT and Grok models use `responses`, and everything
else uses `chat_completions`, open-weight models such as `openai/gpt-oss-120b` included.
OpenCode decides for itself which API serves each model, for example Qwen over `messages` and
Gemini over `generate_content`, each on its own URL. Its preset follows the catalog, which
records that per model. For a model the catalog lacks it asks Gemini over `generate_content`, and follows the
rule above for the others.

**A decision model** such as Jev can review commands but not hold a conversation. The `typesafe`
preset for it, and how gateways serve them, are in
[auto permissions](auto-permissions.md#systemone).

### Defaults by provider

Each built-in provider brings its preferred API and a default prompt caching strategy, so that neither
has to be known or set. Anthropic's API is `messages`, not `chat_completions`.

- **What the config says wins.** An `api` or `caching` beside `preset` replaces the default, like
  any other key.
- **The preferred API stands in for `api`**, so [`api_by_model`](#in-config) still goes first: a
  glob that matches the model, then a configured `api`, then the provider's default.

- **An entry with no `preset` and no `api` gets the same defaults** when its `base_url` is exactly a
  built-in provider's. An error from the API that this chose names `"api": "chat_completions"` as the
  way back.
- **Caching follows the API and the model.** `messages` marks what to cache (`markers`), and so does
  `chat_completions` for Claude and Qwen models behind a gateway. Everything else is `prefix`.
- **OpenAI, xAI, Mistral, and Cerebras are sent the session's ID** as `prompt_cache_key`, so that the
  provider finds the cache again. A key in `extra_body` replaces it, and `null` sends none.

### Local

| Preset | Base URL | API |
|---|---|---|
| `ollama` | `http://127.0.0.1:11434/v1` | `chat_completions` |
| `lmstudio` | `http://127.0.0.1:1234/v1` | `chat_completions` |
| `llamacpp` | `http://127.0.0.1:8080/v1` | `chat_completions` |

Setup asks each for its models, waiting at most 300 ms, only while setup is open, and only on this
machine. A server that answers in the shape that preset expects is offered as running. None needs a
key, and none is sent one unless the entry names it.

### Everything else

Searching in setup also finds the providers in the models.dev catalog, marked
**From models.dev**.
Servo fills in the URL and key variable from there and uses `chat_completions`, or `messages`
where the catalog says the provider speaks it. **Another address** takes any URL and asks which
API it speaks, what to call it, and whether it needs a key.

The catalog is downloaded, so a wrong entry could send a key to the wrong place. Before the key
is asked for, setup shows the whole address and asks for a yes. It also:

- leaves out a provider whose URL is not HTTPS, except on this machine
- asks for each blank in a URL, such as the account in `https://${SNOWFLAKE_ACCOUNT}...`, and
  for the whole URL where the catalog has none
- lists the variables that are set when the catalog names several, since some hold an account
  name, and never offers one that filled a blank

### In config

```jsonc
"providers": {
  "anthropic": { "preset": "anthropic", "api_key_env": "ANTHROPIC_API_KEY" },
  "work-gateway": {
    "base_url": "https://llm.example.com/v1",
    "api": "chat_completions",
    "api_by_model": { "claude-*": "messages" },
    "base_url_by_api": { "messages": "https://llm.example.com/anthropic/v1" }
  }
}
```

- **`preset`** names a built-in one. Any key beside it wins over the preset's value, and a new
  Servo version can correct a URL without an edit.
- **`api_by_model`** picks the API by a glob on the model ID. The most specific glob wins, by
  the number of characters that are not `*`, and `*` also matches `/`. Two that tie on a model
  are an error naming both. A model that matches none uses `api`.
- **`base_url_by_api`** is for a provider whose URL differs by API.
- All are user-only, like every key that decides where a key or a conversation is sent. So are
  `backup` and `backup_switch` [below](#backup-models), as `model.permissions` is
  ([auto permissions](auto-permissions.md)) and unlike the model roles a project may set: a
  repository must not be able to choose where a conversation goes during an outage.
- A provider with no `preset` speaks `chat_completions` unless its URL is a
  [built-in provider's](#defaults-by-provider).
- A provider's catalog facts and prices are looked up by its preset's catalog name, so
  renaming `anthropic` to `work` loses nothing.

## Keys

The config file never holds a key, only `api_key_env` or `api_key_secret`.

- When one of the preset's variables is set, setup offers to use it, and nothing is stored. When
  several are, it lists them, and the config names the chosen one.
- A pasted key goes to the OS keychain as `provider/<name>`.
- With no keychain, or with the `secrets` plugin off, setup names the variable to set, or takes the
  name of another. It never falls back to a file. It tries the keychain before it asks for a key, so
  nobody pastes one that cannot be kept.
- The key field shows how many characters it holds and nothing else. A key never reaches the
  transcript, prompt history, the log, or a command's arguments.

## Setup

`servo` opens setup when no default model is configured, before it opens a session, and leaving it
leaves Servo. `/provider add` opens the same screens later, and so does the last row of
[the picker](#choosing-a-model).

1. **Provider.** Presets, with a note on those whose variable is set or whose server is
   running. Typing searches.
2. **Key.** Use the variable, or paste one. Skipped for a local server.
3. **Check.** One free request that needs the key, described below.
4. **Model.** The models that key can use, in the [picker](#choosing-a-model). Skipped when the picker
   opened setup, because it comes back with them.
5. **Permissions.** Who checks commands, [below](#who-checks-commands). Only in the first setup, and skipped without the reviewer's plugin.
6. **Your setup.** Whether to bring it from the other coding tools that are there, as [`/import`](other-harnesses.md#in-the-first-setup) does. Only in the first setup, and skipped without one of them.
7. **Done.** The config is written, and the session starts on that model with no restart.

- Nothing is written before the last step. `Esc` goes back a step, then leaves.
- The write keeps the file's comments and order. If the file is not valid, setup says where
  and changes nothing.
- In a session it asks whether the model is for this session, for new ones too, or for later.
- What is typed before a step is on screen is dropped, because it may be a key and the prompt is
  underneath.

**Checking a key** sends no conversation and costs nothing. Most providers' model list needs
the key. OpenRouter's and Vercel's do not, so their key and credit endpoints are used. For a
provider with neither, OpenCode among them, setup says the key was not checked. A rejected key,
a wrong URL, and no network each get their own message, and the owner can go back, try again, or
continue anyway. An empty balance is reported only for OpenRouter and Vercel, which have a free
way to ask. Elsewhere it shows on the first message.

`servo run`, with nothing set up, exits `2` and names `servo provider add`. A project's own
default model counts as set up only when its provider is.

### Who checks commands

The first setup asks which model reviews commands in [`auto`](auto-permissions.md). It lists the small model beside the chosen one, which is
recommended, the chosen one, Jev, any other model, and two choices without a model: ask me (`manual`) and run everything (`all`).

- **`Enter` takes the recommendation.** `Esc` goes back to the model, and nothing is written until a choice is made.
- **Each choice says what it costs, who receives the commands, and what stands behind it**, in a pane beside the list, or under it where the
  terminal is narrow. The cost is an estimate for 100 checks.
- **A company that gets nothing yet is named before its key is asked for**, as when [choosing a reviewer](auto-permissions.md#choosing-the-reviewer) later.
- **The mode is always written, and the reviewer only when it isn't the recommended one**, so a better small model of a later Servo reaches the owner.
- After it, one line says who checks, and that `/permissions` changes it.

### From a script

```
servo provider add <preset|url> [--name NAME] [--api API] [--model ID] [--default]
                   [--reviewer] [--key-env VAR | --key-stdin] [--no-check]
servo provider ls | show <name> | rm <name> | test <name> [--probe]
```

- `add` asks nothing. What is missing is an error that names the flag. A name that is already
  configured, and an API that no enabled plugin implements, are refused: only the guided setup offers
  another name.
- `add --reviewer` also names the model as [the permission reviewer](auto-permissions.md#choosing-the-reviewer).
- `rm` removes the config entry and the stored key, and refuses while a model role or a backup
  names the provider.
- `test` asks the endpoint for its models, saves the list, and shows what is known of each
  model the config names and who says so. An endpoint with no list passes. It exits 1 when the endpoint
  fails or refuses the key, and 2 for a name that is not configured or a key that is not set.
- `test --probe` also sends the paid requests that
  [ADR-0053](../adr/0053-discover-models-and-capabilities.md) allows, after saying how many: a plain one,
  one for each effort level nothing settles, one with a JSON schema, and one for each configured
  `tool_choice`, `parallel_tool_calls`, and `seed` that `request_params` does not declare. It probes the
  default model when the provider serves it, else the only one configured there, and otherwise asks for
  one. Each asks for at most 16 tokens of output. Images and PDFs are not probed.
- `/provider` lists, and `/provider add|rm|test` match. `rm` asks first, and refuses the provider of
  the session's model. A change applies to the open session at once. During a turn the config is
  changed, and Servo says to run `/reload`.
- From a `bash` call, only `ls` and `show` run, and neither prints more of a key than where it
  comes from.

## Choosing a model

`/model` with no argument opens a picker over the whole band of the terminal. `/model <name>`
switches without it. The owner approved it as a
[drivable mock](https://claude.ai/artifact/7wrmXxj5QpCT4sh1ps1mcc).

```
╭ Models ───────────────────────────────────── In use: anthropic/claude-opus-5-6 ╮
│ / to search                                                                    │
│ anthropic                                                                      │
│ ● claude-opus-5-6                                            1M       $4 / $20 │
│   claude-haiku-5-5                                           1M  $0.10 / $0.50 │
│   9 more                                                                       │
│                                                                                │
│ + Add a provider                                                               │
├────────────────────────────────────────────────────────────────────────────────┤
│ anthropic/claude-haiku-5-5                                                     │
│ Effort     [model's choice] low  medium  high  xhigh  max                      │
│ Reads      Images and PDFs                                                     │
│ Switching  Reads this conversation again, 142K tokens, about 1 cent            │
╰ Prices: in / out per 1M tokens ────────────────────────────────────────────────╯
```

- It lists the models each configured provider offers, from the listings
  [ADR-0053](../adr/0053-discover-models-and-capabilities.md#decision) caches. Opening it refreshes a list
  that is over a day old, where the key was already read. A provider that cannot list shows the
  catalog's models for it, or those the config names, and says which.
- The list has the keyboard when it opens, here and in setup: the arrows or `j` and `k` move, and `/`
  starts a search. `Esc` ends the search and stays on the row it found, then leaves.
- `Enter` uses a model, `Ctrl+S` also makes it the default, `←` and `→` change its effort, and
  `Ctrl+R` asks the providers again.
- A provider that cannot be used has one row that says why: no key, a refused key, a server that is
  not running, or no answer.
- Models that the catalog says cannot call tools are left out, since Servo cannot work with
  them. Searching for one by name still finds it, with that reason.
- An unknown window or price is left blank, and unknown effort levels are called unknown.
- Choosing applies between turns. A model whose window is smaller than the conversation cannot be
  chosen, and both numbers are shown.
- The session answers what it offers (`SessionDriver::models`, `session.models` on the wire), because
  a session in a process of its own is the one that knows its config and its conversation. The surface
  draws it (`FrontendServices::pick_model`).

## Backup models

```jsonc
"model": {
  "default": "anthropic/claude-opus-5-6",
  "backup": ["openai/gpt-6.2-sol"],
  "backup_switch": "auto"            // or "ask"
},
"providers": { "openai": { "models": {
  "gpt-5-mini": { "backup": ["google/gemini-flash-latest"] }
} } }
```

A model's own `backup` list is used if it has one, else `model.backup`. With neither, a
failure ends the turn as it does today.

### When it switches

After the ordinary retries run out, on:

- a rate limit, an overloaded provider, or a server error
- no connection, or no reply in time

Never on a rejected key, an empty balance or used-up quota, a request the provider calls
invalid, a conversation too long for the model, or a refusal. Those need the owner, or would
fail anywhere.

**Only before a reply has started.** One that breaks off partway ends the turn as today,
because the transcript already holds text that another model would repeat. A switch can happen
in the middle of a turn, between two requests.

### What it does

- Backups are tried in order. One is skipped, with the reason recorded, when its key is missing
  or the keychain is locked, when a model-switch hook refuses it, or when it cannot read an image
  or file the conversation holds, has a window too small for it, or has no known price while a
  cost limit is set. A backup gets two tries before the next.
- When the backup in use fails too, the main model is tried first, then its other backups.
- When all fail, the session is back on the model it was on, and the turn ends with the first model's error, naming each backup and why it
  did not work.
- **The round starts over on the backup.** Its key is read first, then `model.changed` is
  recorded, and the request is built again from the start, request hooks included. A request
  built for the first model has the wrong effort, options, and price, and reusing it would let a
  dearer backup pass a cost limit unchecked. It counts as one more request in budgets.
- The effort level carries over when the backup has it. Otherwise its own default is used. It is
  not remembered as the owner's choice for that model.
- For as long as a backup answers, the [attention line](../DESIGN.md#the-attention-line) says `Opus 5.6 is not
  answering, using GPT-6.2 Sol as your backup for now`, in the owner's words. When the main model takes over
  from a backup, a line in the conversation ends in `back on` and its name. `/inspect` says
  what was wrong with the provider.
- What the new model can read of earlier thinking is in [provider APIs](provider-apis.md#thinking).
- **Each session decides for itself.** An agent that is rate limited does not move the others.
  The summarizer and decision models use the same rules, except that nobody is asked first. What a
  skipped one lacked is in their error, not in an event. The [reviewer](auto-permissions.md#the-reviewer)
  has less time. Titles have no backup: a session without one keeps its first message.

### Asking first

With `"ask"`, Servo asks before the first backup is tried: switch, keep trying, or stop. Keeping on
starts the ordinary retries again, and asks again after them. Declining stops. An agent's question
goes to the session above it, named and recorded there like a
[permission question](permissions.md#questions-from-agents), in the box of a model's own question. In a
headless run it does not switch, and the error says why. A detached session waits, unless
[`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached) says otherwise.

### Going back

The session stays on the backup until the owner picks a model with `/model`. **Resuming the
session returns to the main model**, and switches again if that still fails. The main model is
the last one the owner chose, not the last one used.

A fork starts on the main model, as a resume does. An agent that takes its parent's model starts
on the one the parent is using now, because the outage is still on.

## Records

- `model.changed` has `reason`, which is `owner` where it is absent or `backup`, and for a backup
  `from`, the model it left, and `error_kind`. The main model is the last one changed by the owner. The
  request that failed is closed by a `model.retry` with no wait.
- `model.backup_skipped` has `provider`, `model`, and `reason`.
- `model.request` already records the provider, model, and API of each request, so replay does
  not depend on `api_by_model` as it is now.

## Failure modes

| Failure | What happens |
|---|---|
| The keychain is locked or refuses | Setup says so and offers the variable |
| Two providers would have one name | In the guided setup the second is offered as `<name>-2`, and can be renamed. `servo provider add` refuses it |
| A local server stops | Its models show as not running. A request fails with the address |
| A preset is removed in a later version | The config entry fails with the keys to set by hand |
| The catalog was never downloaded | Built-in presets work. Search finds only those |
| The model list is empty | Setup takes a model ID as text |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Setup is ready to use | At most 400 ms, local servers included | By hand |
| The picker opens with 1,000 models | At most 100 ms from the cache | By hand |
| Starting with a provider set up | No new network request, except the wait below | By hand |

**The first catalog is waited for.** A machine that has no models.dev catalog yet has no prices, windows, or effort
levels, and cannot follow a gateway's own choice of API. So the check in the guided setup, and then the first session
that a person opens, wait up to 3 seconds for it. One that takes longer goes on in the background, and a failed one is
tried again the next day.

## Testing

The tests of the terminal surface, the host, and the core cover the cases of each row with mock
servers. End-to-end tests take the first start, `/provider`, and the picker through the real binary.


| Area | Cases |
|---|---|
| Setup | A variable that is set; a pasted key; a local server; an untested provider, with a plain HTTP URL, a blank in its URL, and several variables; any URL; each failed check; back and leave at every step; a config with comments; an invalid config |
| Keys | A key appears in no log, transcript, history, argument, or error; no keychain |
| Commands | Each verb and flag; `rm` of one in use; refused from a `bash` call |
| Config | `preset` with an override; `api_by_model` by the most specific glob; `base_url_by_api`; today's configs unchanged; a tie; each new key refused in a project, `backup` and `backup_switch` included |
| Picker | Search, effort, default, refresh; a provider that cannot list; no tools; a window too small |
| Backup | Each cause that switches and each that does not; in the middle of a turn; each reason to skip; all fail; across APIs; a cost limit that a dearer backup would pass; a hook that refuses; an agent alone; a fork; `ask`, answered and with nobody; staying, `/model`, and resume |

## Out of scope

- **Azure OpenAI.** "Another address" may reach some deployments, and is not tested for it.
- **Tools a provider runs itself**, such as its web search. They work outside `bash` and the
  owner's permissions.
- **Signing in with a subscription.** Already deferred on the roadmap.
- **Bedrock and Vertex.** `F130`.
