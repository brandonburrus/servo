import type * as Servo from "servo-protocol";
import type { IconName } from "../ui/icons";
import { type Finding, bringsOf, hooksOf, serversOf } from "./own-packages";
import { logoOf, placeOf } from "./own-servers";
import { type Choice, type Control, type Group, type Row, type RowsOf, modelName } from "./pages";
import { short, spelled } from "./seen";
import type { Json, Settings } from "./settings";
import { effortName, sentence, told } from "./words";
import { SHOW_FILE } from "./system";

/** A page for one agent, server or Agent Plugin, of the owner or of the project at `root`. Without a name it is for a new one. */
export interface Part {
  is: "agent" | "skill" | "hook" | "server" | "server-edit" | "plugin" | "plugin-review";
  root: string | null;
  name: string;
}
const PARTS: readonly Part["is"][] = ["agent", "skill", "hook", "server", "server-edit", "plugin", "plugin-review"];

export const partAt = (is: Part["is"], name: string, root: string | null = null) => [is, encodeURIComponent(root ?? ""), encodeURIComponent(name)].join("/");
export function partIn(at: string): Part | null {
  const [is, root, name, ...rest] = at.split("/");
  if (rest.length || name === undefined || !(PARTS as readonly string[]).includes(is!)) return null;
  return { is: is as Part["is"], root: decodeURIComponent(root!) || null, name: decodeURIComponent(name) };
}
/** The page that one of them belongs to. */
export const homeOf = ({ is }: Part) => (is === "agent" ? "agents" : is === "skill" ? "skills" : is === "hook" ? "hooks" : is.startsWith("server") ? "mcp" : "plugins");
/** Where the way back leads. */
export const backOf = (it: Part) =>
  it.is === "server-edit" && it.name ? partAt("server", it.name, it.root) : it.root !== null ? `workspace/${it.root}` : homeOf(it);

export const failed = (id: string, label: string, problem: { message: string; hint?: string | undefined } | null | undefined): Row[] =>
  problem ? [{ id, label, bad: told(problem) }] : [];
export const warned = (all: Servo.Warning[]): Row[] =>
  all.map((it, n) => ({ id: `warning ${n}`, label: sentence(spelled(it.message)), help: sentence(spelled(it.hint)), icon: "triangle-alert", isWarning: true }));
/** A menu for `names`, with what is set in between when it is none of them. */
function among(names: Record<string, string>, at: string, set: (id: string) => void, called = (it: string) => it): Control {
  // The numbers among the keys would come first.
  const choices: Choice[] = Object.entries(names).map(([id, name]) => ({ id: id.trim(), name }));
  return { is: "menu", at, choices: choices.some((it) => it.id === at) ? choices : [{ id: at, name: called(at) }, ...choices], set };
}

// Agents

export function agentsPage(it: Settings, { kept, limit }: RowsOf): Group[] {
  const count = (key: string, names: Record<string, string>, or: number, called?: (it: string) => string): Control =>
    among(names, String(it.value(key) ?? or), (id) => it.set(key, Number(id)), called);
  return [
    {
      name: "For all agents", rows: [
        { ...kept("agents.max_running", "At once", "Others wait their turn"), control: count("agents.max_running", { 1: "1", 2: "2", 4: "4", 8: "8", 16: "16" }, 8) },
        {
          ...kept("agents.max_depth", "Agents that start agents", it.value("agents.max_depth") === 0 ? "No session can start an agent" : undefined),
          control: count("agents.max_depth", { 0: "No agents at all", 1: "Not allowed", 2: "1 level", 3: "2 levels", 4: "3 levels" }, 2, (at) => `${Number(at) - 1} levels`),
        },
        {
          ...kept("agents.caution_at", "Point out when many run", "Servo then tells the model how many there are"),
          control: count("agents.caution_at", { " 1000": "Never", 2: "More than 2", 4: "More than 4", 8: "More than 8" }, 4, (at) => `More than ${at}`),
        },
      ],
    },
    {
      name: "Stop an agent at", rows: [
        limit("agents.limits.cost", "Cost", 1, "Unless the agent has its own limit"), limit("agents.limits.tokens", "Tokens", 1e5),
        limit("agents.limits.requests", "Requests to the model", 10),
      ],
    },
    { name: "Your agents", rows: agentRows(it, null) },
  ];
}

/** The agents of the owner, or of the project at `root`. */
export function agentRows(it: Settings, root: string | null): Row[] {
  const { agents } = it;
  return [
    ...(agents.of(root) ?? []).map((one): Row => ({
      id: `agent ${one.name}`, icon: "bot", label: spelled(one.name),
      help: [one.description && spelled(one.description), !one.editable && `From ${spelled(short(one.path))}`].filter(Boolean).join(". ").replace("..", "."),
      text: [one.model && modelName(it, one.model), one.effort && effortName(one.effort)].filter(Boolean).join(", ") || undefined,
      // One in a folder of another tool is that tool's.
      ...(one.editable ? { act: { name: "Edit", go: partAt("agent", one.name, root) } }
        : it.host.isAway ? {} : { act: { name: SHOW_FILE, run: () => it.host.reveal(one.path) } }),
    })),
    ...failed("agents", "Agents", agents.problem(root)), ...warned(agents.warnings(root)),
    {
      id: "agent/", icon: "bot-plus", label: "New agent", help: root === null ? "Its own instructions, model and limits" : "For everyone who works on it",
      act: { name: "Add", go: partAt("agent", "", root) },
    },
  ];
}

// Plugins

/** The harness plugins that can be off, by the start of their keys. Those that Servo or this app needs are not here. */
const BUILT_IN: [id: string, icon: IconName | null, name: string, help: string][] = [
  ["checkpoints", "undo-2", "Checkpoints", "Lets you undo changes to files"],
  ["worktree", "folder-git-2", "Worktrees", "Gives sessions their own copy of the files"],
  ["btw", "messages-square", "Side questions", "Ask without adding to the conversation"],
  ["agents", "bot", "Agents", "Hands work to other agents"],
  ["jobs", "monitor-cog", "Background jobs", "Keeps servers and long commands running"],
  ["workflows", "workflow", "Workflows", "Plans that several agents carry out"],
  ["automations", "clock-fading", "Automations", "Starts work by itself"],
  ["goals", "goal", "Goals", "Works on until something is reached"],
  ["compaction", "arrows-to-axis-dashed-horizontal", "Compaction", "Makes room when the context fills up"],
  ["memory", "brain", "Memory", "Keeps notes for later sessions"],
  ["reflection", "sprout", "Reflection", "Looks for what to learn from finished sessions"],
  ["search", "search", "Web search", "Finds and reads pages"],
  ["skills", "scroll-text", "Skills", "Steps that Servo follows when the work comes up"],
  ["mcp", null, "MCP servers", "Tools and prompts from other programs"],
  ["context_files", "files", "Instructions in files", "Reads AGENTS.md and the like"],
  ["hooks", "square-arrow-right-exit", "Hooks", "Runs your own programs when something happens"],
  ["widgets", "widget", "Widgets", "Small programs that show something in the app"],
  ["voice", "mic", "Voice", "Turns what you say into text"],
  ["github", null, "GitHub", "Pull requests and issues in sessions"],
  ["auto_merge", "git-merge", "Auto-Merge", "Brings a pull request to its merge"],
  ["copilot", null, "GitHub Copilot", "Its models, with your subscription"],
];
export const BUILT_IN_IDS = BUILT_IN.map(([id]) => id);

export function pluginsPage(it: Settings, { kept, flip }: RowsOf): Group[] {
  const { packages } = it;
  return [
    {
      name: "Agent Plugins", rows: [
        ...(packages.all ?? []).map((one): Row => {
          const { about, state, update } = one;
          const refusal = packages.refusal(about.name);
          const review = { name: "Review…", go: partAt("plugin-review", about.name) };
          const unread = typeof state === "object" ? state.partly_approved : 0;
          const row: Row = {
            id: `package ${about.name}`, icon: "toy-brick", label: spelled([about.name, about.version].filter(Boolean).join(" ")), help: bringsOf(about) || undefined,
            bad: refusal && told(refusal), act: { name: "Show", go: partAt("plugin", about.name) },
          };
          if (state === "changed") return { ...row, bad: row.bad ?? "Off, because its files changed after you approved them", help: undefined, act: { ...review, name: "What changed" } };
          return {
            ...row, flip: { on: state !== "off", set: (on) => packages.turn(about.name, on) },
            ...(unread ? { warn: `${unread === 1 ? "One part is" : `${unread} parts are`} off until you approve ${unread === 1 ? "it" : "them"}`, act: review }
            : update?.waits ? { warn: `${update.version ? `Version ${spelled(update.version)}` : "A newer version"} runs something else, so it waits for you`, act: review }
            : one.missing?.length ? { warn: `It needs ${spelled(one.missing.join(", "))}` } : {}),
          };
        }),
        ...failed("packages", "Agent Plugins", packages.problem),
        { id: "package/", icon: "plus", label: packages.all?.length ? "Another Agent Plugin" : "An Agent Plugin", help: "Skills, agents, servers and hooks that somebody shared", act: { name: "Add", go: partAt("plugin-review", "") } },
      ],
    },
    {
      name: "Their updates", rows: [
        { ...kept("packages.auto_update", "Update by themselves", "One that adds a program, a hook or a server still waits for you"), control: flip("packages.auto_update", false) },
        {
          ...kept("packages.min_age_days", "Skip versions newer than", "So that others notice a bad one first"),
          control: among(DAYS, String(it.value("packages.min_age_days") ?? 7), (id) => it.set("packages.min_age_days", Number(id)), (at) => `${at} days`),
        },
      ],
    },
    {
      name: "Built in", rows: BUILT_IN.map(([id, icon, name, help]): Row => {
        const key = `${id}.disabled`;
        return {
          ...kept(key, name, help), ...(icon ? { icon } : id === "mcp" ? { server: null } : { provider: id === "copilot" ? "GitHub Copilot" : "GitHub" }),
          control: { is: "switch", on: it.value(key) !== true, set: (on) => it.set(key, on ? null : true) },
        };
      }),
    },
  ];
}
const DAYS = { 0: "Take any", 3: "3 days", 7: "7 days", 14: "14 days" };

const listed = (all: Servo.PackagePart[]) => spelled(all.map((it) => it.name.replace(/^[^:]*:/, "")).join(", "));
const plainly = (all: Servo.PackagePart[]) => spelled(all.map((it) => it.name).join(", "));
const parts = (all: Servo.PackagePart[] | undefined, id: string, icon: IconName, one: string, names = listed, many = `${one}s`): Row[] =>
  all?.length ? [{ id, icon, label: all.length === 1 ? `1 ${one}` : `${all.length} ${many}`, help: names(all) }] : [];
const WHEN: Record<string, string> = {
  Stop: "when a turn ends", PreToolUse: "before a command", PostToolUse: "after a command", UserPromptSubmit: "with each message",
  SessionStart: "when a session starts", SessionEnd: "when a session ends", SubagentStart: "when an agent starts", SubagentStop: "when an agent ends", PreCompact: "before compaction",
};
/** What Servo says of one that runs whatever is newest. */
const LOOSE = "no version is fixed";

/** What of an Agent Plugin runs outside the sandbox. With `before`, what that did not have says so. `isOffered` while the owner did not approve it. */
export function runsOf(about: Servo.PackageAbout, before?: Servo.PackageAbout, isOffered = false): Row[] {
  const had = new Set((before?.runs ?? []).map((it) => it.line));
  const row = (it: Servo.PackageRun, n: number): Row => {
    const notes = it.notes ?? [];
    const loose = notes.find((one) => one.includes(LOOSE));
    const event = it.command ? undefined : /^a hook at (\S+)/.exec(notes[0] ?? "")?.[1];
    const rest = notes.filter((one) => one !== loose && !(event && one === `a hook at ${event}`));
    return {
      id: `run ${n} ${it.line}`, code: spelled(it.line),
      ...(it.command ? { server: logoOf(/^https?:/.test(it.line) ? { url: it.line } : { command: it.line.split(" ")[0]!, args: it.line.split(" ").slice(1) }), label: `Server ${spelled(it.command)}` }
        : { icon: "square-arrow-right-exit", label: event ? `Hook, ${WHEN[event] ?? `at ${spelled(event)}`}` : "Hook" }),
      help: rest.length ? sentence(spelled(rest.join(". "))) : undefined,
      ...(loose || (before && !had.has(it.line)) ? {
        warn: [before && !had.has(it.line) && "New", loose && "Gets its newest code at every start, so what you approve can change"].filter(Boolean).join(". "),
      } : {}),
    };
  };
  const { harness } = about;
  const isNew = before && !before.harness;
  return [
    ...(harness ? [{
      id: "harness", icon: "puzzle", label: "A plugin for Servo itself, beside each session", code: spelled(harness.line),
      ...(isOffered && (!before || isNew) ? { warn: `${isNew ? "New. " : ""}It runs as you, with your files and your network. Servo can’t hold it back, so add it only if you trust who made it` }
        : before && before.harness?.line !== harness.line ? { warn: "New" } : {}),
    } satisfies Row] : []),
    ...[...serversOf(about), ...hooksOf(about)].map(row),
  ];
}
const POWERS: Record<Servo.HarnessPower, [icon: IconName, label: string]> = {
  commands_before: ["terminal", "See each command before it runs, and stop or change it"],
  commands_after: ["pencil", "Read what commands print, and change what the model sees of it"],
  requests_before: ["arrow-right-left", "Hear of each request to a model, and stop it"],
  turns: ["bot", "Start turns, and ask models at your cost"],
  conversation: ["message-circle", "Read the conversation, and each message as you send it"],
  agents: ["bot", "Start agents at your cost"],
  shell: ["square-terminal", "Run commands in the sandbox, under your permissions"],
  context: ["scroll-text", "Choose what the model still reads of the conversation"],
  servo: ["command", "Use Servo’s own commands, such as memory and agent, at your cost"],
};
/** What a plugin for Servo itself can do in sessions. With `before`, what that could not says so. */
export const powersOf = (about: Servo.PackageAbout, before?: Servo.PackageAbout): Row[] =>
  (about.harness?.can ?? []).map((it) => {
    const [icon, label] = POWERS[it] ?? ["puzzle", sentence(it)];
    return { id: `can ${it}`, icon, label, ...(before && !before.harness?.can?.includes(it) ? { warn: "New" } : {}) };
  });
/** What a plugin for Servo itself adds, besides the rest of its package. */
function addsOf({ harness }: Servo.PackageAbout): Row[] {
  if (!harness) return [];
  const named = (all: string[] | undefined) => all?.map((name) => ({ name }));
  const prompt = harness.prompt?.trim();
  return [
    ...parts(named(harness.tools), "tools", "square-terminal", "command for the model", plainly, "commands for the model"),
    ...parts(named(harness.commands), "slash", "slash", "slash command", (all) => spelled(all.map((it) => `/${it.name}`).join(", "))),
    ...parts(named(harness.canvases), "canvases", "panels-top-left", "canvas", plainly, "canvases"),
    ...parts(named(harness.providers), "providers", "bot", "provider of models", plainly, "providers of models"),
    ...parts(named(harness.sandboxes), "sandboxes", "package", "sandbox", plainly, "sandboxes"),
    ...(prompt ? [{ id: "prompt", icon: "scroll-text", label: "A text that the model reads in every session", help: `“${spelled(prompt)}”` } satisfies Row] : []),
  ];
}
/** What else an Agent Plugin has. */
export const restOf = (about: Servo.PackageAbout): Row[] => [
  ...addsOf(about), ...parts(about.skills, "skills", "scroll-text", "skill"), ...parts(about.commands, "commands", "slash", "command", (all) => spelled(all.map((it) => `/${it.name}`).join(", "))),
  ...parts(about.agents, "agents", "bot", "agent"), ...parts(about.programs?.map((name) => ({ name })), "programs", "square-terminal", "program"),
];
export const skippedOf = (about: Servo.PackageAbout): Row[] =>
  (about.skipped ?? []).map((it, n) => ({ id: `skipped ${n}`, label: sentence(spelled(it.what)), help: sentence(spelled(it.why)) }));

/** One Agent Plugin that is installed. */
export function packageOf(it: Settings, one: Servo.PackageListing, does: { finding: Finding | null; looks: () => void; isLooking: boolean }): Group[] {
  const { packages } = it;
  const { about, state } = one;
  const { name } = about;
  const own = ((it.own("packages.overrides") ?? {}) as Record<string, { auto_update?: boolean }>)[name]?.auto_update;
  const refusal = packages.refusal(name);
  const news = does.finding?.is === "none" ? does.finding.why : one.update ? `${one.update.version ? `Version ${spelled(one.update.version)}` : "A newer version"} is there` : undefined;
  return [
    {
      name: "", rows: [
        {
          id: "on", label: "Use this Agent Plugin", help: state === "changed" ? undefined : "In new sessions", bad: refusal && told(refusal),
          ...(state === "changed" ? { warn: "Off, because its files changed after you approved them", act: { name: "What changed", go: partAt("plugin-review", name) } }
            : { control: { is: "switch", on: state !== "off", set: (on: boolean) => packages.turn(name, on) } }),
        },
        {
          id: "version", label: about.version ? `Version ${spelled(about.version)}` : "Version", help: [spelled(short(about.from)), spelled(about.at)].filter(Boolean).join(", "),
          ...(news ? { warn: news } : {}),
          act: one.update && does.finding === null ? { name: "Review…", go: partAt("plugin-review", name) } : { name: does.isLooking ? "Looking…" : "Look for updates", run: does.looks },
        },
        ...(one.follows ? [{
          id: "updates", label: "Updates",
          control: {
            is: "menu", at: own === undefined ? "same" : own ? "itself" : "hand",
            choices: [{ id: "same", name: "Like the others" }, { id: "itself", name: "By themselves" }, { id: "hand", name: "Only by hand" }],
            set: (id) => void (id === "same" ? packages.unset(name, "auto_update") : packages.set(name, { updates_by_itself: id === "itself" })).then(() => it.read()),
          },
        } satisfies Row] : []),
      ],
    },
    { name: "What it runs", rows: runsOf(about) },
    { name: "What it can do in your sessions", rows: powersOf(about) },
    { name: "What it brings", rows: restOf(about) },
    {
      name: "Variables it may see", rows: (about.variables ?? []).map((one): Row => {
        const { given } = one;
        const at = !given ? NOT : typeof given === "object" && "environment" in given ? SHELL : KEPT;
        const isMissing = !given && !one.has_default;
        return {
          id: `variable ${one.name}`, label: spelled(one.name), isCode: true,
          help: given && typeof given === "object" && "secret" in given ? `The secret ${spelled(given.secret)}` : one.in_environment ? undefined : given ? "Your shell doesn’t have it" : "Set it in your shell to give it",
          ...(isMissing ? { warn: about.harness ? "Without it, some of it may not work" : "What asks for it doesn’t start without it" } : {}),
          control: {
            is: "menu", at, choices: [{ id: NOT, name: "Not given" }, { id: SHELL, name: "From my shell" }, ...(at === KEPT ? [{ id: KEPT, name: given === "settings" ? "In the settings file" : "A secret" }] : [])],
            set: (id) => void packages.set(name, { variable: { name: one.name, from: id === SHELL ? { environment: one.name } : null } }),
          },
        };
      }),
    },
    { name: "Left out", rows: skippedOf(about) },
  ];
}
const NOT = "not";
const SHELL = "shell";
const KEPT = "kept";

// MCP servers

export const serversPage = (it: Settings): Group[] => [{ name: "", rows: serverRows(it, null) }];

/** The MCP servers of the owner, or of the project at `root`. */
export function serverRows(it: Settings, root: string | null): Row[] {
  const { servers } = it;
  const all = servers.of(root) ?? [];
  return [
    ...all.map((one): Row => {
      const { isSigningIn, checked, isBusy } = servers.looked(root, one.name);
      const wantsIn = checked?.state === "needs_sign_in" && !one.signed_in;
      const row: Row = {
        id: `server ${one.name}`, server: logoOf(one.definition), label: spelled(one.name), act: { name: "Show", go: partAt("server", one.name, root) },
        ...(one.package ? { help: `Comes with the Agent Plugin ${spelled(one.package)}` } : { [(one.definition as { url?: string } | undefined)?.url ? "help" : "code"]: spelled(placeOf(one.definition)) || undefined }),
      };
      if (one.package) return { ...row, act: { name: "Show", go: partAt("plugin", one.package) } };
      if (one.state === "needs_approval") return { ...row, warn: "It is off until you approve it", act: { name: "Look at it", go: partAt("server", one.name, root) } };
      return {
        ...row, text: one.state === "off" ? "Off" : isSigningIn ? "Waiting for your browser" : one.signed_in ? "Signed in" : wantsIn ? "Signed out" : undefined,
        ...(wantsIn && !isSigningIn && !isBusy ? { act: { name: "Sign in…", run: () => void servers.signIn(root, one.name) } } : {}),
      };
    }),
    ...failed("servers", "MCP servers", servers.problem(root)), ...warned(servers.warnings(root)),
    {
      id: "server/", icon: "plus", label: all.length ? "Another server" : "A server", help: root === null ? "Tools and prompts from a program or a site" : "For everyone who works on it",
      act: { name: "Add", go: partAt("server-edit", "", root) },
    },
  ];
}

/** What a server offers, `isWhole` with every tool. */
export function offersOf(checked: Pick<Servo.McpChecked, "tools" | "prompts" | "resources">, server: string | null, it: Settings, isWhole: boolean, flip: () => void): Group[] {
  const { tools = [], prompts = [], resources = [] } = checked;
  const shown = isWhole || tools.length <= FEW + 1 ? tools : tools.slice(0, FEW);
  const said = (about: string | null | undefined) => (about ? firstOf(spelled(about)) : undefined);
  return [
    {
      name: tools.length === 1 ? "1 tool" : `${tools.length} tools`, rows: !tools.length ? [] : [
        ...shown.map((one, n): Row => ({ id: `tool ${n}`, label: spelled(one.title || one.name), help: said(one.description) })),
        ...(tools.length > FEW + 1 ? [{ id: "more", label: isWhole ? "That is all of them" : `${tools.length - FEW} more`, act: { name: isWhole ? "Show fewer" : "Show", run: flip } } satisfies Row] : []),
      ],
    },
    {
      name: prompts.length === 1 ? "1 prompt" : `${prompts.length} prompts`,
      rows: prompts.map((one, n): Row => ({
        id: `prompt ${n}`, label: spelled(one.title || one.name), help: said(one.description),
        ...(server === null ? {} : { act: { name: "Use", run: () => it.host.writeMessage(`/${server}:${one.name.replace(/[^\w\-./]/gu, "_")} `) } }),
      })),
    },
    {
      name: "Files and data", rows: !resources.length ? [] : [{ id: "resources", icon: "files", label: resources.length === 1 ? "1 source" : `${resources.length} sources`, help: spelled(resources.slice(0, 8).map((one) => one.label).join(", ")) }],
    },
  ];
}
const FEW = 3;
/** The first sentence. What a tool says of itself is written for the model, and can be pages long. */
function firstOf(text: string): string {
  const first = /^[\s\S]*?[.!?](?=\s|$)/.exec(text.trim())?.[0] ?? text.trim().split("\n")[0]!;
  return first.length > 160 ? `${first.slice(0, 157).trimEnd()}…` : first.replace(/\.$/, "");
}

// Storage

/** A size as Servo's settings count it, by powers of 1024. */
export function room(bytes: number): string {
  let at = bytes / 1024;
  let unit = "KB";
  for (const larger of ["MB", "GB", "TB"]) {
    if (at < 1023.5) break;
    at /= 1024;
    unit = larger;
  }
  return bytes ? `${unit === "KB" ? Math.max(1, Math.round(at)) : at.toFixed(at < 9.95 ? 1 : 0).replace(/\.0$/, "")} ${unit}` : "Nothing";
}
const readable = (size: string) => (size === "none" ? "No limit" : size.replace(/^([\d.]+)\s*([KMGT])i?B$/i, "$1 $2B"));
const SIZES = { all: ["4GiB", "8GiB", "16GiB", "32GiB", "none"], one: ["500MiB", "1GiB", "4GiB", "none"] };

export function storagePage(it: Settings, { kept }: RowsOf): Group[] {
  const { stored } = it;
  const { report, problem } = stored;
  const size = (key: string, sizes: string[], or: string): Control =>
    among(Object.fromEntries(sizes.map((one) => [one, readable(one)])), String(it.value(key) ?? or), (id) => it.set(key, id as Json), readable);
  const outside = (name: string) => report?.outside?.find((one) => one.name === name);
  const { welcome } = it.server.state.is === "ready" ? it.server.state : { welcome: null };
  const shows = (path: string): Pick<Row, "act"> => (it.host.isAway || !welcome ? {} : { act: { name: "Show", run: () => it.host.reveal(`${welcome.home}/${path}`) } });
  const [worktrees, voice, logs] = [outside("worktrees"), outside("voice model"), outside("logs")];
  const next = spelled(report?.next ?? "").replaceAll(/([KMGT])iB/g, "$1B").replace(/^Next trim: /, "");
  return [
    {
      name: "Limits", rows: [
        { ...kept("session.storage.limit", "All sessions together"), control: size("session.storage.limit", SIZES.all, "16GiB") },
        { ...kept("session.storage.session_limit", "One session", "Also while it is open"), control: size("session.storage.session_limit", SIZES.one, "1GiB") },
        {
          ...kept("session.storage.trim_after_days", "Trim sessions unused for", "Conversations always stay"),
          control: among({ 7: "7 days", 30: "30 days", 90: "90 days", " 0": "Never" }, String(it.value("session.storage.trim_after_days") ?? 30), (id) => it.set("session.storage.trim_after_days", Number(id)), (at) => `${at} days`),
        },
        ...(report ? [{ id: "next", label: "Next", help: sentence(next), act: { name: "Free up now…", run: () => stored.asksToTrim(null) } } satisfies Row] : []),
        ...failed("storage", "What the sessions take", problem),
      ],
    },
    {
      name: "Largest sessions", rows: (report?.largest ?? []).filter((one) => one.bytes > 0).map((one): Row => {
        const root = stored.roots.get(one.id);
        const space = it.spaces.find((each) => each.root === root);
        const isChat = stored.chats.has(one.id);
        const refusal = stored.refusal(one.id);
        return {
          id: `stored ${one.id}`, label: one.title ? spelled(one.title) : "A session without a title", help: [isChat ? "Chat" : space?.name, room(one.bytes)].filter(Boolean).join(", "),
          ...(isChat ? { icon: "message-circle" } : space ? { space } : { icon: "folder" }), bad: refusal && told(refusal),
          control: {
            is: "menu", at: one.kept ? "keep" : "trim", choices: [{ id: "trim", name: "Trim when unused" }, { id: "keep", name: "Always keep" }],
            set: (id) => void stored.keep(one.id, id === "keep"),
          },
          ...(one.removable > 0 && !one.kept ? { act: { name: "Trim…", run: () => stored.asksToTrim(one) } } : {}),
        };
      }),
    },
    {
      name: "Not part of the limit", rows: !report ? [] : [
        ...(worktrees ? [{
          id: "worktrees", icon: "folder-git-2", label: "Worktrees", help: `${worktrees.note ? `${sentence(spelled(worktrees.note))}. ` : ""}Servo never removes one to save space`,
          text: room(worktrees.bytes ?? 0), ...(worktrees.bytes ? shows("worktrees") : {}),
        } satisfies Row] : []),
        ...(voice?.bytes ? [{ id: "voice", icon: "mic", label: "Speech model", help: "Remove it with servo voice rm", text: room(voice.bytes) } satisfies Row] : []),
        ...(logs ? [{ id: "logs", icon: "files", label: "Servo’s own logs", text: room(logs.bytes ?? 0), ...(logs.bytes ? shows("logs") : {}) } satisfies Row] : []),
      ],
    },
    {
      name: "Your files", rows: !welcome ? [] : [{ id: "settings file", icon: "settings", label: "Settings file", help: `${spelled(short(`${welcome.home}/config.json`))}, shared with the terminal`, ...shows("config.json") }],
    },
  ];
}
/** The limit of all sessions together, or `null` for none. */
export function limitOf(it: Settings): string | null {
  const at = String(it.value("session.storage.limit") ?? "16GiB");
  return at === "none" ? null : readable(at);
}
