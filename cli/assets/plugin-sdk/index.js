// The SDK for plugins of Servo. Servo puts this beside a plugin and replaces it when the version
// changes, so edits here do not last.

const PROTOCOL = 1;

/** What a tool, a hook, or a slash command may throw to have only its message shown. */
export class PluginError extends Error {
  name = "PluginError";
}

export function defineTool(name, tool) {
  return { ...tool, name };
}

export function createCanvas(canvas) {
  return canvas;
}

// Standard output carries the messages, so what a plugin prints goes to standard error.
const write = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write.bind(process.stderr);

const waiting = new Map();
const running = new Map();
let last = 0;
let joined = false;

function send(message) {
  write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
}

function ask(method, params = {}) {
  const id = ++last;
  return new Promise((resolve, reject) => {
    waiting.set(id, { resolve, reject });
    send({ id, method, params });
  });
}

function textOf(result) {
  if (result === undefined || result === null) return "";
  return typeof result === "string" ? result : JSON.stringify(result, null, 2);
}

function offeredTool(tool) {
  const { name, about, input, asks, reads, tools } = tool;
  return { name, about, input, asks, reads, subtools: tools?.map(offeredTool) };
}

function offeredCanvas({ name, title, icon, about, page, input, actions = {} }) {
  const offered = Object.entries(actions).map(([action, { about, input, reads }]) => ({
    name: action,
    about,
    input,
    reads,
  }));
  return { name, title: title ?? name, icon, about, page, input, actions: offered };
}

export async function joinSession(plugin = {}) {
  if (joined) throw new PluginError("joinSession can be called only once");
  joined = true;
  if (!process.env.SERVO_PLUGIN_PROTOCOL) {
    throw new PluginError("Servo starts a plugin itself: servo --plugin <folder>");
  }
  const { about = "", tools = [], hooks = {}, commands = {}, canvases = [], prompt } = plugin;
  const listeners = new Map();

  const session = {
    id: "",
    cwd: process.cwd(),
    servo: "",
    model: undefined,
    async send(text, { cause = "" } = {}) {
      await ask("session.send", { text, cause });
    },
    async tell(text) {
      await ask("session.tell", { text });
    },
    context: () => ask("session.context"),
    async dropMessages(messages) {
      await ask("session.context.edit", { op: "drop", messages });
    },
    async summarizeMessages(messages, text) {
      await ask("session.context.edit", { op: "summarize", messages, text });
    },
    async pinMessages(messages) {
      await ask("session.context.edit", { op: "pin", messages });
    },
    async unpinMessages(messages) {
      await ask("session.context.edit", { op: "unpin", messages });
    },
    async rename(title) {
      await ask("session.rename", { title });
    },
    async log(message, { hint } = {}) {
      await ask("session.log", { message, hint });
    },
    on(event, listener) {
      const all = listeners.get(event) ?? new Set();
      listeners.set(event, all.add(listener));
      return () => all.delete(listener);
    },
    status: {
      async set(text) {
        await ask("status.set", { text: text ?? undefined });
      },
    },
    ui: {
      async ask(question) {
        return (await ask("ui.ask", { question })).text;
      },
      async confirm(question) {
        return (await ask("ui.ask", { question, choices: ["Yes", "No"] })).choices?.[0] === "Yes";
      },
      async choose(question, choices) {
        return (await ask("ui.ask", { question, choices })).choices?.[0];
      },
      async chooseSeveral(question, choices) {
        return (await ask("ui.ask", { question, choices, multiple: true })).choices ?? [];
      },
    },
    models: {
      async ask({ instructions = "", input, schema, model, maxOutputTokens }) {
        const params = { instructions, input, schema, model, max_output_tokens: maxOutputTokens };
        const said = await ask("models.ask", params);
        const { text, complete, cost_micros } = said;
        return { text, complete, model: said.model, costMicros: cost_micros };
      },
    },
    shell: {
      async run(line, { about = "", timeout, input } = {}) {
        const ran = await ask("shell.run", { line, about, timeout_s: timeout, input });
        const { exit_code, stdout, stderr, cut, problem } = ran;
        return { exitCode: exit_code, stdout, stderr, cut, problem };
      },
    },
    agents: {
      async start(task, { label, model, instructions, readOnly } = {}) {
        const params = { task, label, model, instructions, read_only: readOnly };
        const { id } = await ask("agents.start", params);
        return {
          id,
          wait: () => ask("agents.wait", { id }),
          async send(text) {
            await ask("agents.send", { id, text });
          },
          async stop() {
            await ask("agents.stop", { id });
          },
        };
      },
    },
    canvas: {
      async open(name, input) {
        await ask("canvas.open", { name, input });
      },
      async update(name, data) {
        await ask("canvas.update", { name, data });
      },
      async close(name) {
        await ask("canvas.close", { name });
      },
    },
    store: {
      session: store("session"),
      project: store("project"),
      user: store("user"),
    },
  };

  const tree = new Map(tools.map((tool) => [tool.name, tool]));

  async function runTool({ call, command, subcommand, arguments: args }, signal) {
    const top = tree.get(command);
    const tool = subcommand ? top?.tools?.find(({ name }) => name === subcommand) : top;
    try {
      return { text: textOf(await tool.run(args, { session, signal, call })) };
    } catch (error) {
      return { text: shown(error), is_error: true };
    }
  }

  async function runHook({ subagent = false, at }, signal) {
    const context = { session, signal, subagent };
    switch (at.point) {
      case "tool_before": {
        const said = await hooks.toolBefore({ line: at.line, about: at.about }, context);
        if (said?.refuse !== undefined) return { answer: "refuse", reason: said.refuse };
        if (said?.line !== undefined) return { answer: "change", text: said.line };
        return { answer: "continue" };
      }
      case "tool_after": {
        const ran = { line: at.line, text: at.text, exitCode: at.exit_code };
        const said = await hooks.toolAfter(ran, context);
        if (said?.text !== undefined) return { answer: "change", text: said.text };
        return { answer: "continue" };
      }
      case "model_before": {
        const said = await hooks.modelBefore({ model: at.model, messages: at.messages }, context);
        if (said?.refuse !== undefined) return { answer: "refuse", reason: said.refuse };
        return { answer: "continue" };
      }
      default:
        throw new PluginError(`there is no hook ${at.point}`);
    }
  }

  async function runCommand({ call, name, args }, signal) {
    const ui = {
      ...session.ui,
      async print(text) {
        await ask("ui.print", { call, text });
      },
      async fill(text) {
        await ask("ui.fill", { call, text });
      },
      async pick(title, items) {
        const rows = items.map((item) => (typeof item === "string" ? { label: item } : item));
        const sent = rows.map(({ label, detail }) => ({ label, detail }));
        const { index } = await ask("ui.pick", { call, title, items: sent });
        return index === undefined ? undefined : items[index];
      },
      async page(title, text) {
        await ask("ui.page", { call, title, text });
      },
    };
    const said = await commands[name].run(args, { session, signal, ui });
    if (typeof said === "string") await ui.print(said);
    return {};
  }

  const boards = new Map(canvases.map((canvas) => [canvas.name, canvas]));

  function withCanvas(name) {
    const canvas = {
      update: (data) => session.canvas.update(name, data),
      close: () => session.canvas.close(name),
    };
    return { session, canvas };
  }

  async function startCanvas({ name, input }) {
    const canvas = boards.get(name);
    const opened = await canvas.open?.(input, withCanvas(name));
    // Without a page in its folder, it says where its own server has one.
    if (canvas.page) return { result: opened };
    return { address: opened?.url && String(opened.url), title: opened?.title };
  }

  async function stopCanvas({ name }) {
    await boards.get(name).close?.(withCanvas(name));
    return {};
  }

  async function actOnCanvas({ name, action, input }) {
    return { result: await boards.get(name).actions[action].run(input, withCanvas(name)) };
  }

  const methods = {
    "tool.run": runTool,
    "hook.run": runHook,
    "command.run": runCommand,
    "canvas.start": startCanvas,
    "canvas.act": actOnCanvas,
    "canvas.stop": stopCanvas,
  };

  async function answer({ id, method, params }) {
    const stop = new AbortController();
    // Slash commands have numbers of their own, and are not canceled.
    const call = method === "command.run" ? undefined : params?.call;
    if (call !== undefined) running.set(call, stop);
    try {
      const run = methods[method];
      if (!run) throw new PluginError(`the plugin has no ${method}`);
      send({ id, result: await run(params, stop.signal) });
    } catch (error) {
      send({ id, error: { code: -32000, message: shown(error) } });
    } finally {
      if (call !== undefined) running.delete(call);
    }
  }

  function happened({ event, ...details }) {
    for (const listener of listeners.get(event) ?? []) {
      // A fault in one is not the end of the plugin.
      Promise.resolve()
        .then(() => listener(details))
        .catch((error) => session.log(`${event}: ${shown(error)}`).catch(() => {}));
    }
  }

  // What comes before the plugin has its session waits until the code after `await joinSession`
  // ran, which is where it makes what its tools use.
  let held = [];
  function take(message) {
    if (message.method === "cancel") running.get(message.params.call)?.abort();
    else if (held) held.push(message);
    else if (message.method === "event") happened(message.params);
    else answer(message);
  }

  function heard(line) {
    if (!line.trim()) return;
    const message = JSON.parse(line);
    if (message.method) return take(message);
    const asked = waiting.get(message.id);
    waiting.delete(message.id);
    if (message.error) asked?.reject(new PluginError(message.error.message));
    else asked?.resolve(message.result);
  }

  // `readline` also ends a line at U+2028, which JSON may hold as it is.
  let rest = "";
  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (part) => {
    const lines = part.split("\n");
    lines[0] = rest + lines[0];
    rest = lines.pop();
    lines.forEach(heard);
  });
  // Servo is done with it, and whatever it still does is not wanted.
  process.stdin.on("end", () => process.exit(0));

  const start = await ask("join", {
    protocol: PROTOCOL,
    about,
    tools: tools.map(offeredTool),
    hooks: [
      hooks.toolBefore && "tool_before",
      hooks.toolAfter && "tool_after",
      hooks.modelBefore && "model_before",
    ].filter(Boolean),
    commands: Object.entries(commands).map(([name, { about, usage }]) => ({ name, about, usage })),
    canvases: canvases.map(offeredCanvas),
    prompt,
  });
  Object.assign(session, start.session, { servo: start.servo });
  setImmediate(() => {
    const before = held;
    held = undefined;
    before.forEach(take);
  });
  return session;
}

function store(scope) {
  return {
    get: async (key) => (await ask("store.get", { scope, key })).value,
    async set(key, value) {
      await ask("store.set", { scope, key, value });
    },
    async delete(key) {
      await ask("store.set", { scope, key });
    },
  };
}

function shown(error) {
  if (error instanceof PluginError) return error.message;
  return error instanceof Error ? `${error.name}: ${error.message}` : String(error);
}
