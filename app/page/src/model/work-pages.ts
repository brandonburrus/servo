import { bringsSkills, counted } from "./own-packages";
import { type Handler, eventOf, lineOf } from "./own-hooks";
import { failed, partAt, warned } from "./own-pages";
import { type Choice, type Control, type Group, type Row, type RowsOf, modelName, modelsOf } from "./pages";
import { short, spelled } from "./seen";
import type { Settings } from "./settings";
import { MODES, told } from "./words";
import { SHOW_FILE } from "./system";

// Git

export function gitPage(it: Settings, { kept, flip, pick, limit }: RowsOf): Group[] {
  const number = (key: string, label: string, or: number, help?: string): Row => ({
    ...kept(key, label, help), control: { is: "number", at: Number(it.value(key) ?? or), from: 1, step: 1, set: (value) => it.set(key, value === or ? null : value) },
  });
  const wakes = (key: string, label: string, help?: string): Row => ({ ...kept(key, label, help), control: flip(key, true) });
  return [
    {
      name: "New sessions", rows: [
        { ...kept("worktree.auto", "Give each its own worktree", "A copy of the files on a branch of its own"), control: flip("worktree.auto", false) },
        {
          ...kept("worktree.default_prefix", "Branches begin with", `Such as ${[it.value("worktree.default_prefix") ?? "agents", "quiet-otter-3f2"].filter(Boolean).join("/")}`),
          control: { is: "text", keeps: true, at: String(it.value("worktree.default_prefix") ?? "agents"), set: (text) => it.set("worktree.default_prefix", text.trim() === "agents" ? null : text.trim()) },
        },
      ],
    },
    {
      name: "Auto-Merge", rows: [
        {
          ...kept("auto_merge.merge", "When a pull request is ready"),
          control: pick("segments", "auto_merge.merge", [{ id: "none", name: "Leave it to me" }, { id: "ask", name: "Ask me" }, { id: "auto", name: "Merge it" }], "ask"),
        },
        wakes("auto_merge.ci", "Fix failed checks"), wakes("auto_merge.conflicts", "Fix merge conflicts"),
        wakes("auto_merge.comments", "Work on review comments"),
        wakes("auto_merge.reply", "Reply to them", "Under your name"), wakes("auto_merge.resolve", "Mark them as resolved"),
      ],
    },
    {
      name: "Auto-Merge stops and asks after", rows: [
        number("auto_merge.limits.fixes", "Pushes", 5), number("auto_merge.limits.same_check", "Tries at the same check", 3),
        { ...limit("auto_merge.limits.cost", "Cost", 1), control: { is: "number", unit: "$", at: Number(it.value("auto_merge.limits.cost") ?? 10), from: 0.01, step: 1, set: (value) => it.set("auto_merge.limits.cost", value) } },
      ],
    },
    {
      name: "Undo", rows: [
        number("checkpoints.max_history", "Steps to go back in a session", 50, "Older ones are dropped"),
      ],
    },
  ];
}

// Skills

export const ONLY = { owner: "Only you", model: "Only Servo", nobody: "Nobody" };

export function skillRows(it: Settings, root: string | null): Row[] {
  const { skills } = it;
  return [
    ...(skills.of(root) ?? []).map((one): Row => ({
      id: `skill ${one.name}`, icon: "scroll-text", label: spelled(one.name),
      help: [spelled(one.description).replace(/\.$/, ""), !one.editable && `From ${spelled(short(one.path.replace(/\/[^/]+\/SKILL\.md$/, "")))}`].filter(Boolean).join(". "),
      text: one.starts && one.starts !== "both" ? (ONLY as Record<string, string>)[one.starts] : undefined,
      ...(one.editable ? { act: { name: "Edit", go: partAt("skill", one.name, root) } }
        : it.host.isAway ? {} : { act: { name: SHOW_FILE, run: () => it.host.reveal(one.path) } }),
    })),
    ...failed("skills", "Skills", skills.problem(root)), ...warned(skills.warnings(root)),
    {
      id: "skill/", icon: "plus", label: "New skill", help: root === null ? "Steps that Servo follows when the work comes up" : "For everyone who works on it",
      act: { name: "Add", go: partAt("skill", "", root) },
    },
  ];
}
export function skillsPage(it: Settings): Group[] {
  const packaged = (it.packages.all ?? []).filter((one) => one.about.skills?.length);
  return [
    { name: "Your skills", rows: skillRows(it, null) },
    {
      name: "From Agent Plugins", rows: packaged.map((one): Row => ({
        id: `skills of ${one.about.name}`, icon: "toy-brick", label: spelled(one.about.name), help: bringsSkills(one.about), text: one.state === "off" || one.state === "changed" ? "Off" : undefined,
        act: { name: "Show", go: partAt("plugin", one.about.name) },
      })),
    },
  ];
}

// Hooks

export const hooksIn = (it: Settings): Handler[] => (it.own("hooks.handlers") ?? []) as unknown as Handler[];

export function hooksPage(it: Settings): Group[] {
  const refusal = it.refusal("hooks.handlers");
  const packaged = (it.packages.all ?? []).map((one) => ({ one, count: (one.about.runs ?? []).filter((run) => !run.command).length })).filter(({ count }) => count);
  const isOff = it.value("hooks.disabled") === true;
  return [
    ...(isOff ? [{ name: "", rows: [{ id: "hooks off", label: "Hooks are off", help: "None of them runs", icon: "triangle-alert", isWarning: true, act: { name: "Turn on", run: () => it.set("hooks.disabled", null) } }] } satisfies Group] : []),
    {
      name: "Your hooks", rows: [
        ...hooksIn(it).map((one, n): Row => ({
          id: `hook ${n}`, icon: one.type === "http" ? "globe" : "square-arrow-right-exit", label: eventOf(one.event)?.name ?? one.event,
          code: spelled(lineOf(one)), help: one.matcher ? `Only for ${spelled(one.matcher)}` : undefined, act: { name: "Edit", go: partAt("hook", String(n)) },
        })),
        ...(refusal ? [{ id: "hooks refused", label: "The last change wasn’t saved", bad: told(refusal) }] : []),
        { id: "hook/", icon: "plus", label: "New hook", help: "Runs your own program when something happens", act: { name: "Add", go: partAt("hook", "") } },
      ],
    },
    {
      name: "From Agent Plugins", rows: packaged.map(({ one, count }): Row => ({
        id: `hooks of ${one.about.name}`, icon: "toy-brick", label: spelled(one.about.name), help: counted(count, "hook"),
        act: { name: "Show", go: partAt("plugin", one.about.name) },
      })),
    },
  ];
}

// Instructions

export function textsPage(it: Settings, { kept, flip }: RowsOf): Group[] {
  const number = (key: string, label: string, or: number, step: number): Row => ({
    ...kept(key, label), control: { is: "number", at: Number(it.value(key) ?? or), from: 1, step, set: (value) => it.set(key, value === or ? null : value) },
  });
  const own = it.value("session.output_instructions");
  return [
    {
      name: "How Servo writes its replies", rows: [
        {
          id: "session.output_instructions", label: "How Servo writes its replies",
          control: {
            is: "area", isLow: true, keeps: true, at: typeof own === "string" ? own : "", hint: "Answer in two or three sentences. Use tables only for numbers.",
            set: (text) => it.set("session.output_instructions", text.trim() ? text : null),
          },
        },
        ...(it.refusal("session.output_instructions") ? [kept("session.output_instructions", "The last change wasn’t saved")] : []),
      ],
      note: "Takes the place of Servo’s own line about it, which asks for plain language. Empty brings that back.",
    },
    {
      name: "Read from each project", rows: [
        { ...kept("context_files.read_nested", "Instructions in subfolders", "Once Servo works in them"), control: flip("context_files.read_nested", true) },
        { ...kept("context_files.claude_rules.enabled", "Rules for Claude Code", ".claude/rules"), control: flip("context_files.claude_rules.enabled", true) },
        { ...kept("context_files.rule_files.enabled", "Rules for Cursor", ".cursor/rules"), control: flip("context_files.rule_files.enabled", true) },
        { ...kept("context_files.instruction_files.enabled", "Instructions for Copilot", ".github/instructions"), control: flip("context_files.instruction_files.enabled", true) },
      ],
      note: "AGENTS.md, CLAUDE.md and GEMINI.md are always read.",
    },
    { name: "Cut a long file after", rows: [number("context_files.max_context_read_lines", "Lines", 200, 50), number("context_files.max_context_read_tokens", "Tokens", 3500, 500)] },
  ];
}

// Projects

const SAME = "same";
/** From what asks least to what asks most. A project can only be stricter than the owner. */
const STRICTER = { "permissions.mode": ["all", "auto", "manual"], "sandbox.network.mode": ["open", "allowlist", "off"] } as const;

/** What the project at `root` sets for everyone who works on it, beside what the owner has everywhere. */
export function projectGroups(it: Settings, root: string): Group[] {
  const { projects } = it;
  if (!projects.isRead(root)) return failed("project", "Its settings", projects.refusal(root)).length ? [{ name: "Settings", rows: failed("project", "Its settings", projects.refusal(root)) }] : [];
  const row = (key: string, label: string, control: Control, help?: string): Row => {
    const bad = projects.refusal(root, key);
    return { id: key, label, help, control, bad: bad && told(bad) };
  };
  const pick = (key: string, label: string, names: Choice[], usual: string, help?: string): Row => {
    const own = projects.own(root, key);
    return row(key, label, {
      is: "menu", at: own === undefined ? SAME : String(own), choices: [{ id: SAME, name: `Same as everywhere: ${usual}` }, ...names],
      set: (id) => projects.set(root, key, id === SAME ? null : id === "true" ? true : id === "false" ? false : id),
    }, help);
  };
  const model = (key: string, label: string, or: string) => {
    const everywhere = it.value(key);
    return pick(key, label, modelsOf(it, String(projects.own(root, key) ?? "")), everywhere ? modelName(it, String(everywhere)) : or);
  };
  const flip = (key: string, label: string, or: boolean, help?: string) =>
    pick(key, label, [{ id: "true", name: "On" }, { id: "false", name: "Off" }], (it.value(key) ?? or) === true ? "on" : "off", help);
  const strict = (key: keyof typeof STRICTER, label: string, names: Record<string, string>, or: string) => {
    const everywhere = String(it.value(key) ?? or);
    const all: readonly string[] = STRICTER[key];
    return pick(key, label, all.slice(all.indexOf(everywhere) + 1).map((id) => ({ id, name: names[id]! })), names[everywhere] ?? everywhere);
  };
  const limit = (key: string, label: string, step: number): Row => {
    const everywhere = it.value(key) as number | undefined;
    const money = key.endsWith(".cost");
    const own = projects.own(root, key) as number | undefined;
    return row(key, label, {
      is: "number", at: own ?? null, none: everywhere === undefined ? "No limit" : `${money ? "$" : ""}${everywhere.toLocaleString("en-US")}`, from: 0, step, ...(everywhere === undefined ? {} : { to: everywhere }),
      ...(money ? { unit: "$" as const } : {}), set: (value) => projects.set(root, key, value),
    });
  };
  return [
    {
      name: "New sessions", rows: [
        model("model.default", "Model", "chosen by Servo"), model("model.summarizer", "Titles and summaries", "same model"),
        flip("worktree.auto", "Give each its own worktree", false), flip("compaction.auto", "Compact by itself when nearly full", false),
      ],
      note: "Saved in the project’s .servo.json, for everyone who works on it.",
    },
    {
      name: "Permissions", rows: [
        strict("permissions.mode", "Commands that no rule covers", Object.fromEntries(MODES.map(([id, name]) => [id, name])), "auto"),
        strict("sandbox.network.mode", "Network", { open: "Open", allowlist: "Some hosts", off: "None" }, "open"),
      ],
      note: "A project can only be stricter than your own settings.",
    },
    { name: "Stop a session at", rows: [limit("budgeting.limits.cost", "Cost", 5), limit("budgeting.limits.tokens", "Tokens", 1e6), limit("budgeting.limits.turns", "Turns", 10)] },
  ];
}
