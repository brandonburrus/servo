// What an extension for GitHub Copilot gets here when it imports "@github/copilot-sdk/extension": its tools,
// slash commands, and canvases become those of a plugin of Servo. What Servo has no match for says so.

import { PluginError, joinSession as join } from "./index.js";

export class CanvasError extends PluginError {
  name = "CanvasError";
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

export const createCanvas = (canvas) => canvas;
export const defineTool = (name, tool) => ({ ...tool, name });
export const approveAll = () => ({ kind: "approve-once" });

/** A name as Servo has them, with lower-case letters, digits, and hyphens. */
function named(name) {
  const cased = name.replace(/([a-z0-9])([A-Z])/g, "$1-$2").toLowerCase();
  return cased.replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40);
}

/** What a handler answers the model with, which can be an object around the text. */
function answered(result) {
  if (typeof result?.textResultForLlm !== "string") return result;
  const { textResultForLlm: text, resultType = "success", error } = result;
  if (resultType !== "success") throw new PluginError(error || text || resultType);
  return text;
}

function schemaOf(parameters) {
  return typeof parameters?.toJSONSchema === "function" ? parameters.toJSONSchema() : parameters;
}

/** Something that Servo has no match for. Looking whether it is there is fine, and using it says what it is. */
function missing(name) {
  const fails = () => {
    throw new PluginError(`Servo has no ${name} for an extension of Copilot`);
  };
  return new Proxy(fails, {
    get: (_, key) => (typeof key === "symbol" || key === "then" ? undefined : missing(`${name}.${key}`)),
  });
}

/** `known`, where all else that somebody looks for is `missing`. */
function orMissing(name, known) {
  return new Proxy(known, {
    get(target, key) {
      if (key in target || typeof key === "symbol" || key === "then") return target[key];
      return missing(`${name}.${key}`);
    },
  });
}

/** The events of Copilot that Servo has too, by its own names. */
const EVENTS = {
  "assistant.turn_start": ["turn.started", () => ({})],
  "session.idle": ["turn.ended", () => ({})],
  "user.message": ["message", ({ text }) => ({ content: text })],
  "session.shutdown": ["session.ended", () => ({})],
};

export async function joinSession(config = {}) {
  const { tools = [], commands = [], canvases = [], hooks = {} } = config;
  const { requestedEnvironmentVariables = [] } = config;
  let session;

  const offeredTool = ({ name, description = "", parameters, handler, skipPermission }) => ({
    name: named(name),
    about: description,
    input: schemaOf(parameters),
    reads: skipPermission,
    async run(args, { call }) {
      const invocation = { sessionId: session.id, toolCallId: String(call), toolName: name };
      return answered(await handler(args, { ...invocation, arguments: args }));
    },
  });

  const offeredCommand = ({ name, description = "", handler }) => [
    named(name),
    {
      about: description,
      async run(args) {
        const command = `/${name} ${args}`.trim();
        await handler({ sessionId: session.id, command, commandName: name, args });
      },
    },
  ];

  const offeredCanvas = (canvas) => {
    const { id, displayName, description, inputSchema, actions = [], open, onClose } = canvas;
    const context = () => ({
      sessionId: session.id,
      extensionId: "servo",
      canvasId: id,
      // Servo has one of each.
      instanceId: id,
      host: { capabilities: { canvases: true } },
      session: { workingDirectory: session.cwd },
    });
    const offered = actions.map(({ name, description = "", inputSchema, handler }) => [
      named(name),
      {
        about: description,
        input: inputSchema,
        run: async (input) => answered(await handler({ ...context(), actionName: name, input })),
      },
    ]);
    return {
      name: named(id),
      title: displayName,
      about: description,
      input: inputSchema,
      actions: Object.fromEntries(offered),
      open: (input) => open({ ...context(), input }),
      close: () => onClose?.(context()),
    };
  };

  session = await join({
    tools: tools.map(offeredTool),
    commands: Object.fromEntries(commands.map(offeredCommand)),
    canvases: canvases.map(offeredCanvas),
  });

  const unheard = Object.keys(hooks).filter((name) => hooks[name]);
  if (unheard.length) {
    const hint = "write them for Servo with the hooks of servo-agent-plugin-sdk";
    await session.log(`Servo does not call these hooks: ${unheard.join(", ")}`, { hint });
  }
  const withheld = requestedEnvironmentVariables.filter((name) => process.env[name] === undefined);
  if (withheld.length) {
    const hint = 'name them in its package.json, as "servo": { "env": ["NAME"] }';
    await session.log(`It asks for variables that it does not have: ${withheld.join(", ")}`, { hint });
  }

  const textOf = (said) => (typeof said === "string" ? said : said.prompt);
  const on = (...given) => {
    const [hears, name] = given.reverse();
    const all = name === undefined ? Object.keys(EVENTS) : [name];
    const stops = all.flatMap((type) => {
      const known = EVENTS[type];
      if (!known) return [];
      const [event, data] = known;
      return [session.on(event, (details) => hears({ type, timestamp: new Date().toISOString(), data: data(details) }))];
    });
    return () => stops.forEach((stop) => stop());
  };
  return orMissing("session", {
    sessionId: session.id,
    workspacePath: undefined,
    capabilities: { ui: { elicitation: false } },
    on,
    async send(said) {
      await session.send(textOf(said));
      return "";
    },
    async sendAndWait(said) {
      const over = new Promise((done) => {
        const stop = session.on("turn.ended", () => done(stop()));
      });
      await session.send(textOf(said));
      await over;
      const { messages } = await session.context();
      const last = messages.findLast(({ role }) => role === "assistant");
      return last && { type: "assistant.message", data: { content: last.text } };
    },
    async log(message) {
      await session.log(message);
    },
    ui: orMissing("session.ui", {
      confirm: (question) => session.ui.confirm(question),
      select: async (question, choices) => (await session.ui.choose(question, choices)) ?? null,
      input: async (question) => (await session.ui.ask(question)) ?? null,
    }),
    async disconnect() {},
  });
}
