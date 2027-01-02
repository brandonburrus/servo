import type * as Servo from "servo-protocol";
import guides from "../design/guides.json";
import ui from "../design/ui.json";
import { commandOf, iconOf, ofKind } from "./commands";
import { type Skill, skillsOf } from "./names";
import type { Drawing } from "./offers";
import { typedIn } from "./rows";
import { capital, cost, titled } from "./words";

/** The colors of the commands that begin something, by the names that the design has for them. */
type Tone = "c1" | "c3" | "c4" | "c7" | "c8" | "flow";
interface Look { icon: string; tone: Tone }

const LOOKS = {
  widgets: { icon: ui.widget, tone: "c4" }, critic: { icon: ui.eye, tone: "c8" }, handoff: { icon: ui.handoff, tone: "c1" },
  goal: { icon: guides.goal, tone: "c7" }, "auto-merge": { icon: ui["git-merge"], tone: "c3" }, workflow: { icon: guides.workflow, tone: "flow" },
} satisfies Record<string, Look>;

export interface Line {
  icon: "message-circle" | "file-diff" | "terminal";
  text: string;
  isCode?: boolean;
  /** What stands at its end, and whether it is good news. */
  end?: string;
  isGood?: boolean;
  counts?: [added: number, removed: number];
}

/** A command that began something, as a card in the conversation: what it began, and how that stands. */
export interface Began {
  icon: string;
  /** The color of its icon. Without one it has the project's. */
  tone?: Tone;
  /** What it began, in words: `Goal`, or `Skill: Release Notes`. */
  title: string;
  /** The command as it was typed. */
  command: string;
  /** What was typed after it. */
  words: string;
  /** Its icon is a shape, not lines. */
  isSolid?: boolean;
  /** The model that reads for the critic. */
  model?: string;
  /** What stands at the right of its title. */
  side?: string;
  isGood?: boolean;
  /** The pull request that its side leads to. */
  pull?: number;
  /** Its words are what a widget is to be. */
  isWidget?: boolean;
  /** Its words are what has to be true at the end. */
  isGoal?: boolean;
  lines?: Line[];
  values?: [name: string, value: string][];
  ticks?: string[];
  note?: string;
  /** How much of its limit it used, from 0 to 1, and what that is in words. */
  used?: { part: number; turns: string; cost: string };
}

/** What was typed, where it stands apart from its command. Names such as `src/a.rs` stay as they are. */
export const apart = (words: string) => (/^[a-z]+[,.!?]?(\s|$)/u.test(words) ? capital(words) : words);

const some = (n: number, one: string) => `${n.toLocaleString("en-US")} ${one}${n === 1 ? "" : "s"}`;
/** Millionths of a dollar. A limit is mostly a round sum. */
const dollars = (micros: number) => cost(micros * 1_000_000);
const limit = (micros: number) => dollars(micros).replace(/\.00$/, "");

const STATES: Record<string, string> = {
  working: "Working", waiting: "Waiting", needs_input: "Needs you", paused: "Paused", met: "Met", ended: "Ended",
};

function goal(it: Servo.GoalFacts): Partial<Began> {
  const isMet = it.state === "met";
  const isOver = isMet || it.state === "ended";
  const { turns = 0, most_turns: most = 0, cost_micros: spent, most_cost_micros: dear = 0 } = it;
  const of = (part: number, whole: number) => (whole > 0 ? Math.min(part / whole, 1) : 0);
  const side = STATES[it.state ?? ""];
  return {
    words: it.goal,
    ...(side ? { side, isGood: isMet } : {}),
    ...(it.check ? { lines: [{ icon: "terminal", text: it.check, isCode: true, isGood: !!it.checked, end: it.checked ? "Passed" : "Not yet" }] } : {}),
    used: {
      part: isMet ? 1 : Math.max(of(turns, most), of(spent ?? 0, dear)),
      turns: isOver ? some(turns, "turn") : `Turn ${Math.min(turns, most || turns)} of ${most}`,
      cost: spent == null ? "" : isOver ? dollars(spent) : `${dollars(spent)} of ${limit(dear)}`,
    },
  };
}

const MERGES: Record<string, string> = {
  owner: "Leaves the merge to you", asks: "Asks you before it merges", servo: "Merges once it is ready",
};

/** What is known of the commands there are, and the skills that a message began with. */
interface Known { commands: Servo.SlashState[] | null; skills?: string[] | undefined }

/** The skills that `text` names, of a message that Servo has when `skills` says what it loaded. */
export const skillsSaid = (text: string, { commands, skills }: Known): Skill[] => skillsOf(text).filter(({ name }) => (
  skills ? skills.includes(name) || skills.includes(commandOf(commands, name)?.name ?? "") : ofKind(commands, name) === "Skill"));

/** What `command` began with the line `typed`, or `null` for a message like any other. */
export function beganBy(typed: string, command?: Servo.CommandFacts | null, known?: Known): Began | null {
  const it = readOf(typed, command) ?? (known ? namedBy(typed, known) : null);
  return it && { ...it, words: apart(it.words) };
}

/** A skill, a prompt of an MCP server, or an agent, which the line `typed` begins with. */
function namedBy(typed: string, known: Known): Began | null {
  const { commands, skills = [] } = known;
  const [, name = "", rest = ""] = /^\/([\p{L}\p{N}\-_:]+)(?:\s+([\s\S]*))?$/u.exec(typed) ?? [];
  const words = rest.trim();
  const kind = ofKind(commands, name);
  if (name === "agents" && kind == null) {
    const [, agent, task] = /^start\s+(?:@([\p{L}\p{N}\-_:]+)\s+)?(\S[\s\S]*)$/u.exec(words) ?? [];
    return task ? { icon: ui.bot, title: agent ? `Agent: ${titled(agent)}` : "Agent", command: agent ? `/agents start @${agent}` : "/agents start", words: task } : null;
  }
  const isSkill = kind === "Skill" || skills.includes(name);
  if (!isSkill && kind !== "MCP prompt") return null;
  // Skills that are named right after it are in the title too. One further on is part of a sentence.
  const all = [name];
  let left = words;
  for (const it of isSkill ? skillsSaid(words, known) : []) {
    const before = words.length - left.length;
    if (it.from !== before || /^\S/.test(words.slice(it.to))) break;
    all.push(it.name);
    left = words.slice(it.to).trimStart();
  }
  if (all.length > 1) {
    return {
      icon: guides["scroll-text"], title: `Skills: ${all.map((it) => titled(it.split(":").at(-1)!)).join(", ")}`, command: all.map((it) => `/${it}`).join(" "), words: left,
    };
  }
  // The plugin or server that it comes from stands before it.
  const [own, ...from] = name.split(":").reverse();
  return {
    ...(isSkill ? { icon: guides["scroll-text"] } : { icon: guides["brand-mcp"], isSolid: true }),
    title: `${isSkill ? "Skill" : "Prompt"}: ${titled(own!)}`, command: `/${name}`, words, ...(from.length ? { side: titled(from.reverse().join(" ")) } : {}),
  };
}

function readOf(typed: string, command?: Servo.CommandFacts | null): Began | null {
  const [, name = "", rest = ""] = /^\/([\p{L}\p{N}\-_:]+)\s*([\s\S]*)$/u.exec(typed) ?? [];
  const words = rest.trim();
  switch (command?.kind) {
    case "critic": {
      const { answer, files = 0, added = 0, removed = 0, model } = command;
      const lines: Line[] = words ? [] : [
        ...(answer ? [{ icon: "message-circle", text: "The last answer" } as const] : []),
        ...(files ? [{ icon: "file-diff", text: some(files, "changed file"), ...(added || removed ? { counts: [added, removed] as [number, number] } : {}) } as const] : []),
      ];
      return { ...LOOKS.critic, title: "Critic", command: "/critic", words, model, lines };
    }
    case "auto_merge": {
      const { pulls = [], ci, comments, conflicts, merges } = command;
      const note = [...(pulls.length ? [] : ["Opens the pull request first"]), ...(MERGES[merges ?? ""] ? [MERGES[merges!]!] : [])];
      return {
        ...LOOKS["auto-merge"], title: "Auto-Merge", command: "/auto-merge", words: "",
        ...(pulls.length ? { side: pulls.map((it) => `#${it}`).join(", ") } : {}), ...(pulls.length === 1 ? { pull: pulls[0]! } : {}),
        ticks: [...(ci ? ["Failed checks"] : []), ...(comments ? ["Review comments"] : []), ...(conflicts ? ["Conflicts"] : [])],
        ...(note.length ? { note: note.join(". ") } : {}),
      };
    }
    case "goal": return { ...LOOKS.goal, title: "Goal", command: "/goal", words, isGoal: true, ...goal(command) };
    case "workflow": {
      const { workflow, inputs = [], steps } = command;
      return {
        ...LOOKS.workflow, title: `Workflow: ${titled(workflow)}`, command: `/${workflow}`, words: "", ...(steps ? { side: some(steps, "step") } : {}),
        values: inputs.map((it) => [capital(it.name.replaceAll(/[-_]/g, " ")), it.value]),
      };
    }
    default:
  }
  // One that is on its way has nothing but its words yet.
  if (name === "goal" && words) return { ...LOOKS.goal, title: "Goal", command: "/goal", words, isGoal: true };
  const widget = name === "widgets" ? /^new\s+([\s\S]+)$/u.exec(words)?.[1] : undefined;
  return widget ? { ...LOOKS.widgets, title: "New Widget", command: "/widgets new", words: widget, isWidget: true } : null;
}

/** The first message of the session that a handoff began, on a card where it was handed off. */
export const handedOff = (words: string): Began => ({ ...LOOKS.handoff, title: "Handoff", command: "/handoff", words: apart(words) });

type Path = Extract<Drawing, { path: string }>;

/** The command that a message begins with, with the icon that stands before it. */
export interface Lead {
  length: number;
  drawing: Path;
  tone: Tone | null;
}

const line = (path: string): Path => ({ path, isSolid: false });
const MCP: Path = { path: guides["brand-mcp"], isSolid: true };

/** What `typed` begins with. `known` has the commands there are, which say where one comes from. */
export function leadOf(typed: string, known: Servo.SlashState[] | null, skills: string[] = []): Lead | null {
  const [whole, name] = /^\/(\p{L}[\p{L}\p{N}\-_:]*)(?: (?:new|start)(?=\s))?(?=\s|$)/u.exec(typed) ?? [];
  if (!whole || !name) return null;
  const kind = known?.find((it) => it.name === name || it.aliases?.includes(name))?.kind;
  const own: Look | null = kind === "Workflow" ? LOOKS.workflow : kind == null && Object.hasOwn(LOOKS, name) ? LOOKS[name as keyof typeof LOOKS] : null;
  const isPrompt = kind === "MCP prompt" || (kind == null && name.includes(":") && !skills.includes(name));
  return {
    length: whole.length, tone: own?.tone ?? null,
    drawing: own ? line(own.icon) : isPrompt ? MCP : (kind == null && !skills.includes(name) && iconOf(name)) || line(guides["scroll-text"]),
  };
}

/** The widget that came of the message at `order`, once the owner turned it on. `yes` has the name for a question about one. */
export function widgetOf(blocks: readonly { block: Servo.Block; order: number }[], order: number): string | null {
  for (const { block } of blocks.slice(blocks.findIndex((it) => it.order === order) + 1)) {
    if (block.kind === "user" && beganBy(typedIn(block.message))?.isWidget) return null;
    if (block.kind !== "question" || block.outcome !== "answered") continue;
    const name = /^Turn on (\S+?)(?: again)?\?$/u.exec(block.title ?? "")?.[1];
    if (name) return name;
  }
  return null;
}
