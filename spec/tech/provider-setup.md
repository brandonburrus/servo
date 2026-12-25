---
type: Technical Spec
title: Provider setup and backup models
description: "The planned guided setup, built-in provider presets, local server detection, key storage, the servo provider and /provider commands, the /model picker, and backup models."
tags: [spec, tech, providers, config, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Provider setup and backup models

**Status**: Approved by the owner on 2026-12-22, only `servo provider test` is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F103`, `F127`) · **Decisions**: [ADR-0053](../adr/0053-discover-models-and-capabilities.md), [ADR-0063](../adr/0063-provider-apis-and-thinking.md)

Anyone should be able to use a model without editing a config file, and keep working when its
provider is down. This spec covers setting a provider up, choosing a model, and switching to a
backup. The [provider APIs](provider-apis.md) spec covers what goes over the wire.

Setup builds on the provider APIs (`F9`) and model discovery (`F126`), so every preset below
works and the model step has a list to show on the day setup ships.

The owner approved the commands, flags, config keys, key bindings, and events below. A change
to one goes back to the owner before it is built.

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
| `xai` | `responses` | `https://api.grok.com/v1` | `XAI_API_KEY` |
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
| `opencode` | By model | One for each API | `OPENCODE_API_KEY` |

`zai` and `zai-coding` appear as one choice that asks which plan the key is for, because the
keys do not work on each other's URL.

**A gateway uses the API of the model's maker**, so a model keeps its own thinking and
caching: Claude models use `messages`, GPT and Grok models use `responses`, and everything
else uses `chat_completions`, open-weight models such as `openai/gpt-oss-120b` included.
OpenCode decides for itself which API serves each model, for example Qwen over `messages` and
Gemini over `generate_content`, each on its own URL. Its preset follows the catalog, which
records that per model, and falls back to the rule above for a model the catalog lacks.

**A decision model** such as Jev can review commands but not hold a conversation. The `typesafe`
preset for it, and how gateways serve them, are in
[auto permissions](auto-permissions.md#systemone).

### Defaults by provider

Each built-in provider brings its preferred API and a default prompt caching strategy, so that neither
has to be known or set. Anthropic's API is `messages`, not `chat_completions`.

The case that prompted it: an entry for `api.anthropic.com` with no `api` line speaks
`chat_completions`. Requests succeed, but Claude caches nothing that way, and Servo does not say so.

- **What the config says wins.** An `api` or `caching` beside `preset` replaces the default, like
  any other key.
- **The preferred API stands in for `api`**, so [`api_by_model`](#in-config) still goes first: a
  glob that matches the model, then a configured `api`, then the provider's default.

**Open questions**

- What the caching strategy is for each provider, and whether it can depend on the model or the API.
- Whether an entry with no `preset` gets these defaults when its `base_url` is a built-in
  provider's, as in the case above. Until that is decided it keeps `chat_completions`.

### Local

| Preset | Looked for at | API |
|---|---|---|
| `ollama` | `http://127.0.0.1:11434` | `chat_completions` |
| `lmstudio` | `http://127.0.0.1:1234` | `chat_completions` |
| `llamacpp` | `http://127.0.0.1:8080` | `chat_completions` |

Setup asks each address for its models, waiting at most 300 ms, only while setup is open, and
only on this machine. A server that answers in the shape that preset expects is offered as
running. None needs a key.

### Everything else

Searching in setup also finds the providers in the models.dev catalog, marked **untested**.
Servo fills in the URL and key variable from there and uses `chat_completions`, or `messages`
where the catalog says the provider speaks it. **Other** takes any URL and asks which API it
speaks.

The catalog is downloaded, so a wrong entry could send a key to the wrong place. Before the key
is used, setup shows the host and the variable and asks for a yes. It also:

- refuses a URL that is not HTTPS, except on this machine
- asks for each blank in a URL, such as the account in `https://${SNOWFLAKE_ACCOUNT}...`, and
  for the whole URL where the catalog has none
- asks which variable holds the key when the catalog lists several, since some hold an account
  name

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
- A provider with no `preset` keeps working as it does today, `chat_completions` included, unless
  the open question on [defaults](#defaults-by-provider) changes that.
- A provider's catalog facts and prices are looked up by its preset's catalog name, so
  renaming `anthropic` to `work` loses nothing.

## Keys

The config file never holds a key, only `api_key_env` or `api_key_secret`.

- When one of the preset's variables is set, setup offers to use it, and nothing is stored. When
  several are, it lists them, and the config names the chosen one.
- A pasted key goes to the OS keychain as `provider/<name>`.
- With no keychain, or with the `secrets` plugin off, setup names the variable to set and says
  where it will be read from. It never falls back to a file.
- The key field shows how many characters it holds and nothing else. A key never reaches the
  transcript, prompt history, the log, or a command's arguments.

## Setup

`servo` opens setup when no default model is configured. `/provider add` opens the same screen
later.

1. **Provider.** Presets, with a note on those whose variable is set or whose server is
   running. Typing searches.
2. **Key.** Use the variable, or paste one. Skipped for a local server.
3. **Check.** One free request that needs the key, described below.
4. **Model.** The models that key can use, in the [picker](#choosing-a-model).
5. **Done.** The config is written, and the session starts on that model with no restart.

- Nothing is written before the last step. `Esc` goes back a step, then leaves.
- The write keeps the file's comments and order. If the file is not valid, setup says where
  and changes nothing.
- When a default model already exists, setup asks before changing it.

**Checking a key** sends no conversation and costs nothing. Most providers' model list needs
the key. OpenRouter's and Vercel's do not, so their key and credit endpoints are used. For a
provider with neither, OpenCode among them, setup says the key was not checked. A rejected key,
a wrong URL, and no network each get their own message, and the owner can go back, try again, or
continue anyway. An empty balance is reported only for OpenRouter and Vercel, which have a free
way to ask. Elsewhere it shows on the first message.

`servo run`, with nothing set up, exits `2` and names `servo provider add`. A project's own
default model counts as set up only when its provider is.

### From a script

```
servo provider add <preset|url> [--name NAME] [--api API] [--model ID] [--default]
                   [--key-env VAR | --key-stdin] [--no-check]
servo provider ls | show <name> | rm <name> | test <name> [--probe]
```

- `add` asks nothing. What is missing is an error that names the flag. A name that is already
  configured, and an API that no enabled plugin implements, are refused: only the guided setup offers
  another name.
- `rm` removes the config entry and the stored key, and refuses while a model role or a backup
  names the provider.
- `test` is built. It asks the endpoint for its models, saves the list, and shows what is known of each
  model the config names and who says so. An endpoint with no list passes. It exits 1 when the endpoint
  fails or refuses the key, and 2 for a name that is not configured or a key that is not set.
- `test --probe` also sends the paid requests that
  [ADR-0053](../adr/0053-discover-models-and-capabilities.md) allows, after saying how many: a plain one,
  one for each effort level nothing settles, one with a JSON schema, and one for each configured
  `tool_choice`, `parallel_tool_calls`, and `seed` that `request_params` does not declare. It probes the
  default model when the provider serves it, else the only one configured there, and otherwise asks for
  one. Each asks for at most 16 tokens of output. Images and PDFs are not probed.
- `/provider` lists, and `/provider add|rm|test` match. A change applies to the open session at
  once.
- From a `bash` call, only `ls` and `show` run, and neither prints more of a key than where it
  comes from.

## Choosing a model

`/model` with no argument opens a picker. `/model <name>` works as it does today.

```
Models                                                  type to search

 anthropic
 > claude-opus-5-6      1M   $4.00 / $20.00    low medium [high] xhigh max
   claude-haiku-5-5     1M   $0.10 /  $0.50    low medium high xhigh max
 ollama
   qwen3.8:32b         40K   free              no levels

 Enter use   Left/Right effort   Ctrl+S use and make default   Ctrl+R refresh
```

- It lists the models each configured provider offers, from the listings
  [ADR-0053](../adr/0053-discover-models-and-capabilities.md#decision) caches. Opening it refreshes a list
  that is over a day old, where the key was already read. A
  provider that cannot list shows the catalog's models for it, marked as not confirmed.
- Models that the catalog says cannot call tools are left out, since Servo cannot work with
  them. Searching for one by name still finds it, with that reason.
- An unknown window, price, or set of levels is left blank, not guessed.
- Choosing applies between turns, as today. A model whose window is smaller than the
  conversation is refused with both numbers.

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
- When all fail, the turn ends with the first model's error, naming each backup and why it
  did not work.
- **The round starts over on the backup.** Its key is read first, then `model.changed` is
  recorded, and the request is built again from the start, request hooks included. A request
  built for the first model has the wrong effort, options, and price, and reusing it would let a
  dearer backup pass a cost limit unchecked. It counts as one more request in budgets.
- The effort level carries over when the backup has it. Otherwise its own default is used. It is
  not remembered as the owner's choice for that model.
- The conversation shows `Switched to openai/gpt-6.2-sol: anthropic is overloaded`, and the
  status row marks the model as a backup.
- What the new model can read of earlier thinking is in [provider APIs](provider-apis.md#thinking).
- **Each session decides for itself.** An agent that is rate limited does not move the others.
  The summarizer and decision models use the same rules.

### Asking first

With `"ask"`, Servo asks before the first backup is tried: switch, keep trying, or stop. An
agent's question queues like a [permission question](permissions.md#questions-from-agents). In a
headless run it does not switch. A detached session waits, unless
[`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached) says otherwise.

### Going back

The session stays on the backup until the owner picks a model with `/model`. **Resuming the
session returns to the main model**, and switches again if that still fails. The main model is
the last one the owner chose, not the last one used.

A fork starts on the main model, as a resume does. An agent that takes its parent's model starts
on the one the parent is using now, because the outage is still on.

## Records

- `model.changed` gains `reason` (`owner`, `backup`, or `resume`), and for a backup the model it
  left and the error kind. The main model is the last one changed by the owner.
- `model.backup_skipped` names a backup and why.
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
| Setup is ready to use | At most 400 ms, local servers included | End-to-end test |
| The picker opens with 1,000 models | At most 100 ms from the cache | In-process test |
| Starting with a provider set up | No new network request | End-to-end test |

## Testing

End-to-end tests with mock servers must cover every row. With the rows in
[provider APIs](provider-apis.md#testing), they are the acceptance test for `F103`.

| Area | Cases |
|---|---|
| Setup | A variable that is set; a pasted key; a local server; an untested provider, with a plain HTTP URL, a blank in its URL, and several variables; any URL; each failed check; back and leave at every step; a config with comments; an invalid config |
| Keys | A key appears in no log, transcript, history, argument, or error; no keychain |
| Commands | Each verb and flag; `rm` of one in use; refused from a `bash` call |
| Config | `preset` with an override; `api_by_model` by the most specific glob; `base_url_by_api`; today's configs unchanged; a tie; each new key refused in a project, `backup` and `backup_switch` included |
| Picker | Search, effort, default, refresh; a provider that cannot list; no tools; a window too small |
| Backup | Each cause that switches and each that does not; in the middle of a turn; each reason to skip; all fail; across APIs; a cost limit that a dearer backup would pass; a hook that refuses; an agent alone; a fork; `ask`, answered and with nobody; staying, `/model`, and resume |

## Out of scope

- **Azure OpenAI.** "Other" may reach some deployments, and is not tested for it.
- **Tools a provider runs itself**, such as its web search. They work outside `bash` and the
  owner's permissions.
- **Signing in with a subscription.** Already deferred on the roadmap.
- **Bedrock and Vertex.** `F130`.
