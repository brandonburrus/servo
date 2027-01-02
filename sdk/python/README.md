# servo-agent-sdk

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://github.com/brandonburrus/servo/raw/HEAD/.github/banner-dark.png" />
  <img src="https://github.com/brandonburrus/servo/raw/HEAD/.github/banner-light.png" alt="Servo — Agentic AI harness designed for simplicity, transparency, and extensibility" width="100%" />
</picture>

Build AI agents into your own Python program. You give an agent instructions and functions to call, and
[Servo](https://getservo.dev) runs the model, the commands, and the sandbox.

- **Your functions are commands.** The model calls them in a real shell, so it can pipe, loop, and filter
  what they print.
- **Sandboxed from the start.** With nothing set, that shell has an empty folder and no network.
- **Any provider.** OpenAI, Anthropic, Google, and every service with an OpenAI-compatible API.
- **Typed answers.** Name a dataclass or a model of Pydantic, and get a value of that type.
- **More when you need it.** Streaming, hooks, permissions, memory, web access, MCP servers, and agents
  that hand tasks to each other.

## Install

```sh
pip install servo-agent-sdk
```

You need [Python](https://www.python.org) 3.10 or later on macOS or Linux, and a key of a model provider. The package
brings the `servo` program with it. On Linux its sandbox needs
[bubblewrap](https://github.com/containers/bubblewrap), such as from `apt install bubblewrap`.

## Your first agent

Save this as `support.py`:

```python
from typing import Annotated

from servo_agent_sdk import Agent, ToolError, tool


@tool
def opening_hours(day: Annotated[str, "The day, such as `monday`."]) -> str:
    """Say when the shop is open on a day."""
    if day == "sunday":
        raise ToolError("the shop is closed on sundays")
    return "9 am to 6 pm"


agent = Agent(
    "support",
    model="openai/gpt-6.2-sol",
    instructions="You help the customers of a bike shop. Be brief.",
    tools=[opening_hours],
)
print(agent.run_sync("When are you open on Monday?").output)
```

Set `OPENAI_API_KEY` and run it with `python support.py`. The model runs `opening-hours --day monday` in its
shell, and your function answers. The docstring and the types become the help that the model reads.

## Hold a conversation

`run_sync` is for scripts. With `asyncio`, write `await agent.run(...)`. Each run of an agent is a
conversation of one message. Open a session for one that goes on, and use `stream` to show the answer while
it is written. This belongs in an `async` function:

```python
from servo_agent_sdk import Text

async with agent.session() as session:
    await session.run("Which tires fit a 28 inch wheel?")
    async for event in session.stream("And for winter?"):
        if isinstance(event, Text):
            print(event.text, end="", flush=True)
```

Something from your program, such as the user you signed in, goes into a session as its `context`. Your
functions can read it, and the model cannot see or change it.

## Get a typed answer

```python
from dataclasses import dataclass
from typing import Annotated


@dataclass
class Triage:
    urgent: bool
    summary: Annotated[str, "One sentence."]


result = agent.run_sync("Triage this message: ...", output=Triage)
if result.output.urgent:
    print(f"Call them: {result.output.summary}")
```

The type can also be a `TypedDict` or a model of [Pydantic](https://docs.pydantic.dev). The package is fully
typed and has no dependencies.

## Decide what it can reach

| You write | The shell of the model has |
|---|---|
| Nothing | An empty folder that is deleted with the session, and no network |
| `shell=Shell.workspace("./data")` | That folder too |
| `shell=Shell.scratch(allow_hosts=["example.com"])` | The network of those hosts |

Your functions run in your program, so they reach whatever it does. Most containers do not let the sandbox
run. [Run it in a container](https://getservo.dev/reference/programmatic-agents-python/#run-it-in-a-container) says what to do there.

One message ends after 50 requests to the model. `limits=Limits(requests=20)` lowers that, and can also limit tokens, cost, and
time.

## Documentation

- [Programmatic Agents in Python](https://getservo.dev/reference/programmatic-agents-python/): the whole guide, with permissions, hooks,
  memory, and other agents
- [If it does not work](https://getservo.dev/reference/programmatic-agents-python/#if-it-does-not-work): what each
  error means
- [Changelog](https://getservo.dev/changelog/) and [issues](https://github.com/brandonburrus/servo/issues)
- The same SDK for [TypeScript](https://www.npmjs.com/package/servo-agent-sdk) and
  [Rust](https://crates.io/crates/servo-agent-sdk)

> [!NOTE]
> Servo is experimental, and each release can break something until 1.0.

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT). The `servo` program that it
brings is under the [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md). The guide says
[what that means for a program you ship](https://getservo.dev/reference/programmatic-agents-python/#license).
