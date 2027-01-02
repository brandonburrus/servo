# servo-agent-sdk

Build AI agents into your own Python program. You give an agent instructions and functions to call, and
[Servo](https://getservo.dev) runs the model, the commands, and the sandbox. The package brings the
`servo` program with it, for macOS and Linux.

```sh
pip install servo-agent-sdk
```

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

Set `OPENAI_API_KEY` and run it. The model calls `opening-hours --day monday` in a sandboxed shell, and your
function answers. In a program that uses `asyncio`, write `await agent.run(...)`. The guide
[Programmatic Agents in Python](https://getservo.dev/reference/programmatic-agents-python/) has the
rest: sessions, what the shell can reach, memory, other agents, hooks, and typed answers.

> [!NOTE]
> Servo is experimental, and each release can break something until 1.0.

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT). The `servo` program that it
brings is under the [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
