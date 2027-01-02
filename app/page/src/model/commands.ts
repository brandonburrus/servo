import type * as Servo from "servo-protocol";
import guides from "../design/guides.json";
import ui from "../design/ui.json";
import { hint } from "./keys";
import { type Asked, type Drawing, type Offer, type Source, fitting } from "./offers";
import { effortName, sentence } from "./words";
import { wordAt } from "./mentions";
import { COMMAND, isShell } from "./typed";

const ICONS: Record<string, string> = { ...ui, ...guides };
const drawing = (icon: string): Extract<Drawing, { path: string }> => ({ path: ICONS[icon] ?? ui.slash, isSolid: icon === "brand-mcp" });

interface Known {
  name: string;
  icon: string;
  note: string;
  /** What of the menus does the same, whose shortcut stands beside it. */
  action?: string;
}

/** The commands in the app's own words, with the icon of their guide in the docs. */
const KNOWN: [group: string, commands: Known[]][] = [
  ["This session", [
    { name: "new", icon: "plus", note: "Start a new session", action: "new" },
    { name: "fork", icon: "git-fork", note: "Try another direction in a copy" },
    { name: "rename", icon: "pencil", note: "Give this session a name" },
    { name: "handoff", icon: "handoff", note: "Go on in a new session with a message you can edit" },
    { name: "plan", icon: "list-todo", note: "Plan with Servo before it changes anything" },
    { name: "goal", icon: "goal", note: "Say what has to be true at the end" },
    { name: "critic", icon: "eye", note: "Have another company’s model look for problems" },
    { name: "btw", icon: "messages-square", note: "Ask a side question" },
    { name: "compact", icon: "arrows-to-axis-dashed-horizontal", note: "Summarize older work to make room" },
    { name: "copy", icon: "copy", note: "Copy the last reply" },
  ]],
  ["Your files", [
    { name: "diff", icon: "file-diff", note: "Show what changed" },
    { name: "undo", icon: "undo-2", note: "Go back to before a change" },
    { name: "branch", icon: "git-branch", note: "Switch to another branch" },
    { name: "worktree", icon: "folder-git-2", note: "Look through worktrees, or make one" },
    { name: "auto-merge", icon: "git-merge", note: "Take the pull request to a merge" },
  ]],
  ["The model", [
    { name: "model", icon: "graph-star", note: "Choose the model" },
    { name: "effort", icon: "signal-high", note: "Choose how hard it thinks" },
    { name: "provider", icon: "route-arrow-right", note: "Set up or test a provider" },
  ]],
  ["What happened", [
    { name: "cost", icon: "gauge", note: "See what this session cost" },
    { name: "usage", icon: "chart-column", note: "Tokens and cost by model and day" },
    { name: "jobs", icon: "monitor-cog", note: "Look through background jobs" },
    { name: "agents", icon: "bot", note: "Watch the agents at work" },
    { name: "workflows", icon: "workflow", note: "Look through workflows, or start one" },
    { name: "inspect", icon: "list-tree", note: "Look through every step", action: "inspector" },
  ]],
  ["Set up", [
    { name: "memory", icon: "brain", note: "See what Servo remembers" },
    { name: "reflect", icon: "sprout", note: "See what Servo learned from your sessions" },
    { name: "permissions", icon: "check-check", note: "Change what may run" },
    { name: "sandbox", icon: "scan-box", note: "See what commands can reach" },
    { name: "mcp", icon: "brand-mcp", note: "MCP servers and what they offer" },
    { name: "widgets", icon: "widget", note: "Small programs that show something" },
    { name: "plugin", icon: "cpu", note: "Turn plugins on or off" },
    { name: "automation", icon: "clock-fading", note: "Tasks that start by themselves" },
    { name: "github", icon: "git-pull-request", note: "Sign in to GitHub, or out" },
    { name: "config", icon: "settings", note: "Open the settings" },
    { name: "storage", icon: "hard-drive", note: "See the disk space it takes" },
    { name: "reload", icon: "refresh-cw", note: "Read settings and plugins again" },
    { name: "changelog", icon: "sparkles", note: "See what is new in Servo" },
  ]],
];

/** Whether the app has a command in its own words, or leaves it out. */
export const isPlaced = (name: string) => HIDDEN.has(name) || iconOf(name) !== null;

/** What the app has menus of its own for, or what only a terminal needs. */
const HIDDEN = new Set(["sessions", "theme", "keybinds", "help", "detach", "quit", "voice", "import", "update"]);

/** The icon of a command that the app knows. */
export function iconOf(name: string): ReturnType<typeof drawing> | null {
  const icon = KNOWN.flatMap(([, all]) => all).find((it) => it.name === name)?.icon;
  return icon ? drawing(icon) : null;
}
/** What had Servo go on by itself, as `woken_by` of a note names it, beside the icon for that. */
const WAKES: Record<string, string> = {
  background_jobs: "monitor-cog", job_output: "monitor-cog", wake_time: "alarm-clock", timer: "alarm-clock", agents: "bot", workflow: "workflow",
  session: "message-square-reply", goals: "goal", "auto-merge": "git-pull-request",
};
/** What a line that Servo says of the session is about, each with the icon that its subject has elsewhere. */
const TOLD: Partial<Record<Servo.NoteAbout, string>> = {
  model: "graph-star", effort: "signal-high", mode: "check-check", permission: "check-check", budget: "gauge", name: "pencil",
  compaction: "arrows-to-axis-dashed-horizontal", plan: "list-todo", goal: "goal", job: "monitor-cog", session: "message-square-reply", wake: "zap",
};
/** The icon beside such a line. */
export const noteIcon = ({ about, woken_by }: Servo.NoteBlock): string => ICONS[(woken_by && WAKES[woken_by]) || TOLD[about] || "info"]!;
/** The icon beside what a command says. */
export const drawingOf = (name: string): Drawing => iconOf(name) ?? drawing("slash");

/** Commands that need something after their name, so `Return` writes the name and does not run them. */
const NEEDS = new Set(["rename", "btw", "effort"]);
const takesWords = (it: Servo.SlashState) => it.kind != null || !!it.usage?.startsWith("<");

/** Commands that come from elsewhere, each kind under a heading of its own. */
const SKILLS = { kind: "Skill", group: "Skills", icon: "scroll-text" };
const KINDS = [
  SKILLS,
  { kind: "Workflow", group: "Workflows", icon: "workflow" },
  { kind: "MCP prompt", group: "MCP prompts", icon: "brand-mcp" },
];
/** A kind without a heading, such as a plugin's command, stands with the skills. */
const kindOf = (it: Servo.SlashState) => KINDS.find((one) => one.kind === it.kind) ?? SKILLS;

/** Every command that can be run here, in the order that the list has them. Unless `commands` `isAll`, those that the app knows are there too. */
export function commandOffers(commands: Servo.SlashState[] | null, run: (name: string) => void, isAll = true): Offer[] {
  const offer = (name: string, group: string, more: Partial<Offer>, waits: boolean): Offer => ({
    id: name, name, group, drawing: drawing("slash"), put: `/${name} `, ...(waits ? {} : { act: () => run(name) }), ...more,
  });
  const has = commands && isAll && new Set(commands.map((it) => it.name));
  const known = KNOWN.flatMap(([group, all]) =>
    all.filter((it) => !has || has.has(it.name)).map((it) =>
      offer(
        it.name, group,
        { drawing: drawing(it.icon), note: it.note, ...(it.action && hint(it.action) ? { tags: [{ text: hint(it.action) }] } : {}) },
        NEEDS.has(it.name),
      ),
    ),
  );
  const names = new Set([...known.map((it) => it.name), ...HIDDEN]);
  const others = (commands ?? []).filter((it) => !names.has(it.name));
  const own = others.filter((it) => it.kind == null).map((it) => offer(it.name, "Others", { note: it.summary }, takesWords(it)));
  const added = KINDS.flatMap((one) =>
    others.filter((it) => it.kind != null && kindOf(it) === one).map((it) =>
      offer(it.name, one.group, {
        drawing: drawing(one.icon), note: it.summary,
        // A prompt says which server has it.
        tags: [{ text: it.kind === "MCP prompt" ? it.name.split(":")[0]! : it.kind! }],
      }, true),
    ),
  );
  return [...known, ...own, ...added];
}

/** The command that is called `name`, in any case, as Servo finds it. */
export function commandOf(all: Servo.SlashState[] | null | undefined, name: string): Servo.SlashState | undefined {
  const own = name.toLowerCase();
  return all?.find((it) => it.name.toLowerCase() === own || it.aliases?.some((one) => one.toLowerCase() === own));
}
export const ofKind = (all: Servo.SlashState[] | null | undefined, name: string) => commandOf(all, name)?.kind;

/** The names of commands and skills, while a message begins with one. */
export const commandsSource = (offers: () => Offer[], none = "No command is called that"): Source => ({
  label: "Commands and skills",
  nameWidth: 116,
  asks(text, at) {
    const typed = /^\/([\p{L}\p{N}\-_:]*)$/u.exec(text)?.[1];
    return typed === undefined || at !== text.length ? null : { from: 0, to: at, typed };
  },
  find(asked, tell) {
    const rows = fitting(offers(), asked.typed, (it) => it.name);
    // Found by its name, a row stands where it fits best, so there are no groups.
    tell({
      rows: asked.typed ? rows.map(({ group: _, ...it }) => it) : rows, none,
    });
  },
});

/** The skills after a `/` further on in a message, which takes any number of them. What follows a command belongs to that. */
export const skillsSource = (commands: () => Servo.SlashState[] | null): Source => ({
  label: "Skills",
  nameWidth: 116,
  asks(text, at) {
    const first = COMMAND.exec(text)?.[0];
    if (isShell(text) || (first && ofKind(commands(), first.slice(1)) !== "Skill")) return null;
    const asked = wordAt(text, at, /(?<!\S)\/([\p{L}\p{N}\-_:]*)$/u);
    return asked?.from ? asked : null;
  },
  find(asked, tell) {
    const skills = (commands() ?? []).filter((it) => it.kind === "Skill");
    const rows = fitting(skills, asked.typed, (it) => it.name).map((it): Offer => ({
      id: it.name, name: it.name, note: it.summary, drawing: drawing("scroll-text"), put: `/${it.name} `,
    }));
    // It can be a path as well.
    tell({ rows, none: "", isAbsent: !rows.length });
  },
});

const EFFORTS: Record<string, [icon: string, note: string]> = {
  low: ["signal-low", "Quick answers"], medium: ["signal-medium", "Everyday work"], high: ["signal-high", "Hard problems"],
  xhigh: ["signal", "Long and difficult work"], max: ["signal", "No limit on thinking"],
};

/** What can follow the name of a command. */
export interface Values {
  efforts(): { levels: string[]; current: string | null };
  setEffort(level: string): void;
  /** Ask Servo. It answers nothing when no session is open. */
  complete(command: string, typed: string): Promise<Servo.Completions | null>;
}

export const valuesSource = (values: Values): Source => {
  const parts = (text: string) => /^\/([\p{L}\p{N}\-_:]+) (.*)$/u.exec(text);
  let text = "";
  return {
    label: "Values",
    nameWidth: 116,
    asks(now, at): Asked | null {
      const found = parts(now);
      if (!found || at !== now.length) return null;
      text = now;
      return { from: now.length - found[2]!.length, to: at, typed: found[2]! };
    },
    find(asked, tell) {
      const command = parts(text)![1]!;
      if (command === "effort" || command === "thinking") {
        const { levels, current } = values.efforts();
        const rows = levels.map((level): Offer => {
          const [icon, note] = EFFORTS[level] ?? ["signal-medium", ""];
          return {
            id: level, name: effortName(level), drawing: drawing(icon), note, group: "How hard it thinks", put: level,
            isCurrent: level === current, act: () => values.setEffort(level),
            ...(level === current ? { tags: [{ text: "Current" }] } : {}),
          };
        });
        return tell({ rows: fitting(rows, asked.typed, (it) => it.name), none: "No such effort", isAbsent: !levels.length });
      }
      void values.complete(command, asked.typed).then((found) => {
        const rows = (found?.rows ?? []).filter((it) => it.value !== asked.typed.trim());
        const own = drawingOf(command);
        tell({
          rows: rows.map((it) => ({
            id: it.value, name: it.label || it.value, drawing: own, put: it.value, ...(it.detail ? { note: sentence(it.detail) } : {}),
          })),
          none: "", isAbsent: !rows.length, isLoose: true,
        });
      });
    },
  };
};
