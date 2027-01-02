// The cases of `tests/agents_in_languages.rs` for the TypeScript SDK. Each prints what came of it as
// JSON, in the words that every language uses, and ends by itself.

import { writeFileSync } from "node:fs";
import { join } from "node:path";

import {
  Agent,
  AgentError,
  AgentLoop,
  type AgentOptions,
  ContextFiles,
  Jobs,
  Mcp,
  Memory,
  type RunEvent,
  SearchService,
  Shell,
  subtool,
  tool,
  ToolError,
  Web,
} from "../../../sdk/typescript/src/index.ts";

const { SERVO: servo = "", MODEL = "", PLACE = "", MCP = "" } = process.env;

const usual: AgentOptions = {
  name: "shop",
  model: "mock/scenario",
  instructions: "You answer for a shop.",
  servo,
  apiKey: "key-of-the-shop",
  settings: { "providers.mock.base_url": MODEL },
};

/** One that runs on any system, since it needs no sandbox. */
function shop(more: Partial<AgentOptions> = {}): Agent {
  return new Agent({ ...usual, shell: Shell.scratch({ unsandboxed: true }), ...more });
}

const order = {
  type: "object",
  properties: { id: { type: "integer", description: "The number of the order." } },
  required: ["id"],
};

const findOrder = tool<{ id: number }>({
  name: "find-order",
  about: "Find one order.",
  input: order,
  run: ({ id }) => `order ${id}`,
});

/** What went wrong, by the name of its kind. */
async function failure(work: Promise<unknown>): Promise<string[]> {
  try {
    await work;
    return ["nothing"];
  } catch (error) {
    if (!(error instanceof AgentError)) throw error;
    return [error.name, error.message];
  }
}

const kindOf = async (work: Promise<unknown>) => (await failure(work))[0];
const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

const mood = {
  type: "object",
  properties: { happy: { type: "boolean" }, score: { type: "integer", minimum: 1 } },
  required: ["happy"],
};

const researcher = { name: "researcher", about: "Finds things out.", instructions: "You look things up." };

const cases: Record<string, () => Promise<unknown>> = {
  async tools() {
    const agent = shop({
      tools: [
        tool<{ id: number }>({
          name: "find-order",
          about: "Find one order.",
          input: order,
          run: ({ id }, { context }) => ({ order: id, of: context.name }),
        }),
        tool({
          name: "shop",
          about: "Run the shop.",
          subtools: {
            open: subtool({ about: "Open it.", run: () => "open" }),
            close: subtool({
              about: "Close it.",
              run() {
                throw new ToolError("it is noon");
              },
            }),
          },
        }),
        tool({ name: "bad", about: "Bad.", run: () => Promise.reject(new Error("secret detail")) }),
        tool({ name: "long", about: "Long.", run: () => "ü€".repeat(300_000) }),
      ],
    });
    const session = await agent.session({ context: { name: "Ada" } });
    const run = session.stream("Where is it?");
    const events: RunEvent[] = [];
    for await (const event of run) events.push(event);
    const { output, usage } = await run.result();
    const commands: unknown[] = [];
    let text = "";
    for (const event of events) {
      if (event.type === "command") commands.push(event.line);
      if (event.type === "output") commands.push(event.exitCode);
      if (event.type === "text") text += event.text;
    }
    const again = await session.run("Thanks");
    return {
      commands,
      text,
      output,
      requests: [usage.requests, again.usage.requests],
      isSameSession: again.session === session.id,
      again: again.output,
    };
  },

  async lists() {
    await shop({ skills: [join(PLACE, "skills")], onQuestion: () => undefined }).run("hi");
    await shop().run("hi");
    const { name, model, servo, apiKey, settings } = usual;
    const shell = Shell.scratch({ unsandboxed: true });
    await new AgentLoop({ name, model, servo, apiKey, settings, shell }).run("hi");
  },

  async typed() {
    const agent = shop({
      settings: {
        ...usual.settings,
        "providers.mock.capabilities.request_params": ["response_format"],
      },
    });
    const session = await agent.session();
    await session.run("hi");
    const { output } = await session.run("how are they?", { output: mood });
    const wrong = await failure(session.run("and now?", { output: mood }));
    await session.run("bye");
    return { output, wrong };
  },

  async ends() {
    const agent = shop({
      limits: { requests: 3 },
      tools: [tool({ name: "go", about: "Go.", run: () => undefined })],
    });
    const session = await agent.session();
    const limit = await kindOf(session.run("go on"));
    const failed = await kindOf(session.run("again"));
    const run = session.stream("once more");
    await wait(200);
    run.interrupt();
    const interrupted = await kindOf(run.result());
    const late = await kindOf(shop({ limits: { timeMs: 300 } }).run("slowly"));
    const aborted = await kindOf(agent.run("never", { signal: AbortSignal.abort() }));
    await session.close();
    return { limit, failed, interrupted, late, aborted, closed: await kindOf(session.run("hi")) };
  },

  async stops() {
    let [begun, stopped] = [0, 0];
    const hold = tool({
      name: "hold",
      about: "Wait.",
      async run(_, { signal }) {
        begun++;
        await new Promise((resolve) => signal.addEventListener("abort", resolve));
        stopped++;
      },
    });
    const session = await shop({ tools: [hold] }).session();
    const run = session.stream("wait");
    while (begun < 1) await wait(10);
    await session.interrupt();
    const interrupted = await kindOf(run.result());
    for await (const event of session.stream("wait")) {
      if (event.type !== "command") continue;
      while (begun < 2) await wait(10);
      break;
    }
    const { output } = await session.run("and now?");
    return { interrupted, output, stopped };
  },

  async asks() {
    let ran = 0;
    const refund = tool<{ id: number }>({
      name: "refund",
      about: "Give money back.",
      input: order,
      asks: true,
      run: ({ id }) => {
        ran++;
        return id;
      },
    });
    const silent = shop({ tools: [refund] });
    const agent = silent.with({
      onPermission({ about, line }) {
        if (line.includes("9")) throw new Error("a bug of the program's");
        return about.join("\n").includes("id: 1") || { refuse: "only the first" };
      },
      onQuestion: ({ choices }) => choices.slice(1),
    });
    await agent.run("both");
    await silent.run("one");
    return { ran };
  },

  async questions() {
    const agent = shop({
      onQuestion({ text, choices }) {
        if (text === "Which color?") return choices.slice(1);
        if (text === "Which size?") return "56 cm";
      },
    });
    return (await agent.run("go")).output;
  },

  async resume() {
    const home = join(PLACE, "home");
    const first = shop({ home });
    const session = await first.session();
    await session.run("remember this");
    const open = await failure(first.resume(session.id));
    await first.close();
    const second = shop({ home });
    const resumed = await second.resume(session.id);
    const { output, usage } = await resumed.run("and this");
    return { open: open[1], output, requests: usage.requests };
  },

  async sandbox() {
    const { output } = await new Agent({ ...usual, tools: [findOrder] }).run("look around");
    return output;
  },

  async workspace() {
    const asked: string[] = [];
    const agent = shop({
      tools: [findOrder],
      shell: Shell.workspace(join(PLACE, "work")),
      onPermission({ line }) {
        asked.push(line);
        return !line.includes("refused");
      },
    });
    await agent.run("work");
    const shell = Shell.workspace(join(PLACE, "work"), { readOnly: true });
    await agent.with({ shell, permissions: "all" }).run("again");
    return asked;
  },

  async refused() {
    const mine = (name: string) => tool({ name, about: "Mine.", run: () => "mine" });
    const one = (more: Partial<AgentOptions>) =>
      shop({ agents: [new Agent({ ...researcher, ...more })] });
    const agents: Record<string, Agent> = {
      model: shop({ model: undefined }),
      servo: shop({ servo: "/no/servo" }),
      name: shop({ tools: [mine("test")] }),
      key: shop({ apiKey: undefined, apiKeyEnv: "NO_SUCH_KEY" }),
      "read-only": shop({ shell: Shell.workspace(join(PLACE, "missing")) }),
      host: shop({ shell: Shell.scratch({ allowHosts: ["http://a b"] }) }),
      files: shop({ tools: [new ContextFiles()] }),
      memory: shop({ tools: [Memory.shared(), mine("memory")] }),
      search: shop({ tools: [new Web({ search: SearchService.exa("") })] }),
      program: shop({ tools: [Mcp.program("shop", "./server")] }),
      url: shop({ tools: [Mcp.http("shop", "http://shop.example/")] }),
      instructions: one({ instructions: "" }),
      hooks: one({ hooks: { runEnd() {} } }),
      shell: one({ shell: Shell.workspace(PLACE) }),
      "another tool": shop({ tools: [mine("x1")] }).with({
        agents: [new Agent({ ...researcher, tools: [mine("x1")] })],
      }),
    };
    const why: Record<string, string> = {};
    for (const [name, agent] of Object.entries(agents)) {
      why[name] = (await failure(agent.session())).join(": ");
    }
    return why;
  },

  async below() {
    const hours = tool({ name: "opening-hours", about: "Say when.", run: () => "9 to 6" });
    const server = Mcp.program("shop", MCP);
    const agent = shop({
      tools: [hours],
      agents: [new Agent({ ...researcher, tools: [findOrder, new Web(), server] })],
    });
    const { output, usage } = await agent.run("Where is it?");
    return { output, requests: usage.requests };
  },

  async hooks() {
    const seen: string[] = [];
    const agent = shop({
      agents: [new Agent(researcher)],
      hooks: {
        toolBefore({ context, subagent, line }) {
          seen.push(`${context.name} ${subagent ? "below" : "above"}: ${line}`);
          if (line === "echo secret") return { line: "echo a secret" };
          if (line.startsWith("rm")) return { refuse: "nothing is deleted here" };
        },
        toolAfter({ line, exitCode, text }) {
          seen.push(`after ${line}: ${exitCode}`);
          if (text.includes("secret")) return { text: text.replaceAll("secret", "[gone]") };
        },
        modelBefore({ model, messages }) {
          if (messages <= 2) seen.push(model);
        },
        async runEnd({ output, usage }) {
          seen.push(`${output} ${usage.requests}`);
        },
      },
    });
    await agent.run("go", { context: { name: "Ada" } });
    return seen;
  },

  async failing_hooks() {
    const fail = () => {
      throw new Error("as it may");
    };
    await shop({ hooks: { toolBefore: fail } }).run("go");
    let end: string | undefined;
    const agent = shop({
      hooks: {
        toolAfter: fail,
        modelBefore: ({ messages }) => (messages > 2 ? { refuse: "that is enough" } : undefined),
        runEnd({ error }) {
          end = error?.message;
          fail();
        },
      },
    });
    const error = await failure(agent.run("go"));
    return { error, isSame: end === error[1] };
  },

  async memory() {
    const shared = shop({ home: join(PLACE, "home") });
    const outputs: string[] = [];
    for (const memory of ["ada@shop.example", "ada@shop.example", "bob@shop.example"]) {
      const agent = shared.with({ tools: [Memory.forUser(memory)] });
      outputs.push((await agent.run("hi")).output);
    }
    outputs.push((await shared.with({ tools: [Memory.shared()] }).run("hi")).output);
    return outputs;
  },

  async jobs() {
    const session = await shop({ permissions: "all", tools: [new Jobs()] }).session();
    return [(await session.run("build it")).output, (await session.run("what runs?")).output];
  },

  async web() {
    await shop({ tools: [new Web({ allowHosts: ["docs.shop.example"] })] }).run("read");
    await shop({ tools: [new Web({ search: SearchService.exa("key-of-exa") })] }).run("read");
  },

  async context_files() {
    const shell = Shell.workspace(join(PLACE, "work"), { unsandboxed: true });
    await shop({ shell, tools: [new ContextFiles()] }).run("go");
  },

  /** It is killed in the middle of this. */
  async killed() {
    const shell = Shell.workspace(PLACE, { unsandboxed: true });
    writeFileSync(join(PLACE, "program"), `${process.pid}\n`);
    await shop({ shell, permissions: "all", tools: [new Jobs()] }).run("run");
  },
};

const came = await cases[process.argv[2] ?? ""]?.();
console.log(JSON.stringify(came ?? null));
