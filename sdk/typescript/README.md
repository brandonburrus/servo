# servo-agent-sdk

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://github.com/brandonburrus/servo/raw/HEAD/.github/banner-dark.png" />
  <img src="https://github.com/brandonburrus/servo/raw/HEAD/.github/banner-light.png" alt="Servo — Agentic AI harness designed for simplicity, transparency, and extensibility" width="100%" />
</picture>

Build AI agents into your own Node program. You give an agent instructions and functions to call, and
[Servo](https://getservo.dev) runs the model, the commands, and the sandbox.

- **Your functions are commands.** The model calls them in a real shell, so it can pipe, loop, and filter
  what they print.
- **Sandboxed from the start.** With nothing set, that shell has an empty folder and no network.
- **Any provider.** OpenAI, Anthropic, Google, and every service with an OpenAI-compatible API.
- **Typed answers.** Name a schema, and get a value of that type.
- **More when you need it.** Streaming, hooks, permissions, memory, web access, MCP servers, and agents
  that hand tasks to each other.

## Install

```sh
npm install servo-agent-sdk zod
```

You need [Node](https://nodejs.org) 22 or later on macOS or Linux, and a key of a model provider. The package
brings the `servo` program with it. On Linux its sandbox needs
[bubblewrap](https://github.com/containers/bubblewrap), such as from `apt install bubblewrap`.

## Your first agent

Save this as `support.ts` in a project with `"type": "module"` in its `package.json`:

```ts
import { Agent, tool, ToolError } from "servo-agent-sdk";
import { z } from "zod";

const openingHours = tool({
  name: "opening-hours",
  about: "Say when the shop is open on a day.",
  input: z.object({ day: z.string().describe("The day, such as `monday`.") }),
  run({ day }) {
    if (day === "sunday") throw new ToolError("the shop is closed on sundays");
    return "9 am to 6 pm";
  },
});

const agent = new Agent({
  name: "support",
  model: "openai/gpt-6.2-sol",
  instructions: "You help the customers of a bike shop. Be brief.",
  tools: [openingHours],
});

const { output } = await agent.run("When are you open on Monday?");
console.log(output);
```

Set `OPENAI_API_KEY` and run it with `node support.ts`. Before Node 22.18 you have to compile it first. The
model runs `opening-hours --day monday` in its shell, and your function answers.

## Hold a conversation

Each `run` of an agent is a conversation of one message. Open a session for one that goes on, and use
`stream` to show the answer while it is written:

```ts
const session = await agent.session();
await session.run("Which tires fit a 28 inch wheel?");

const answer = session.stream("And for winter?");
for await (const event of answer) {
  if (event.type === "text") process.stdout.write(event.text);
}
await session.close();
```

Something from your program, such as the user you signed in, goes into a session as its `context`. Your
functions can read it, and the model cannot see or change it.

## Get a typed answer

```ts
import { z } from "zod";

const Triage = z.object({
  urgent: z.boolean(),
  summary: z.string().describe("One sentence."),
});

const { output } = await agent.run("Triage this message: ...", { output: Triage });
if (output.urgent) console.log(`Call them: ${output.summary}`);
```

Zod is one choice. Any library with Standard JSON Schema works, and so does a plain JSON Schema.

## Decide what it can reach

| You write | The shell of the model has |
|---|---|
| Nothing | An empty folder that is deleted with the session, and no network |
| `shell: Shell.workspace("./data")` | That folder too |
| `shell: Shell.scratch({ allowHosts: ["example.com"] })` | The network of those hosts |

Your functions run in your program, so they reach whatever it does. Most containers do not let the sandbox
run. [Run it in a container](https://getservo.dev/reference/programmatic-agents-typescript/#run-it-in-a-container) says what to do there.

One message ends after 50 requests to the model. `limits: { requests: 20 }` lowers that, and can also limit tokens, cost, and
time.

## Documentation

- [Programmatic Agents in TypeScript](https://getservo.dev/reference/programmatic-agents-typescript/): the whole guide, with permissions, hooks,
  memory, and other agents
- [If it does not work](https://getservo.dev/reference/programmatic-agents-typescript/#if-it-does-not-work): what each
  error means
- [Changelog](https://getservo.dev/changelog/) and [issues](https://github.com/brandonburrus/servo/issues)
- The same SDK for [Python](https://pypi.org/project/servo-agent-sdk/) and
  [Rust](https://crates.io/crates/servo-agent-sdk)

> [!NOTE]
> Servo is experimental, and each release can break something until 1.0.

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT). The `servo` program that it
brings is under the [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md). The guide says
[what that means for a program you ship](https://getservo.dev/reference/programmatic-agents-typescript/#license).
