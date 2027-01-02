# servo-agent-sdk

Build AI agents into your own Node program. You give an agent instructions and functions to call, and
[Servo](https://getservo.dev) runs the model, the commands, and the sandbox. The package brings the
`servo` program with it, for macOS and Linux.

```sh
npm install servo-agent-sdk zod
```

```ts
import { Agent, tool, ToolError } from "servo-agent-sdk";
import { z } from "zod";

const agent = new Agent({
  name: "support",
  model: "openai/gpt-6.2-sol",
  instructions: "You help the customers of a bike shop. Be brief.",
  tools: [
    tool({
      name: "opening-hours",
      about: "Say when the shop is open on a day.",
      input: z.object({ day: z.string().describe("The day, such as `monday`.") }),
      run({ day }) {
        if (day === "sunday") throw new ToolError("the shop is closed on sundays");
        return "9 am to 6 pm";
      },
    }),
  ],
});

const { output } = await agent.run("When are you open on Monday?");
console.log(output);
```

Set `OPENAI_API_KEY` and run it. The model calls `opening-hours --day monday` in a sandboxed shell, and your
function answers. The guide
[Programmatic Agents in TypeScript](https://getservo.dev/reference/programmatic-agents-typescript/) has the
rest: sessions, what the shell can reach, memory, other agents, hooks, and typed answers.

> [!NOTE]
> Servo is experimental, and each release can break something until 1.0.

## License

`servo-agent-sdk` is [MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE-MIT). The `servo` program that it
brings is under the [FSL-1.1-MIT](https://github.com/brandonburrus/servo/blob/main/LICENSE.md).
