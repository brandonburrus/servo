import type * as Servo from "servo-protocol";
import { CHROMIUM, daysOld, isOld } from "./browser/age";
import { type Look, type LookChange, OWN_FONT, POINTS, SYSTEM_FONTS, faceOf } from "./look";
import { type Listing, choicesOf, usable } from "./listing";
import { type Rule, type RuleKind, Settings } from "./settings";
import type { Browsers } from "./browsers";
import type { IconName } from "../ui/icons";
import { agentsPage, pluginsPage, serversPage, storagePage } from "./own-pages";
import { short, spelled } from "./seen";
import { gitPage, hooksPage, skillsPage, textsPage } from "./work-pages";
import { themeRows } from "./theme-rows";
import { ACTIONS, IN_FIELD, holderOf, keyFor, shownKey, withKey } from "./keys";
import { PLACES } from "./widgets";
import { MODES, ago, capital, cost, effortName, sentence, sized, told as inWords } from "./words";
import { HERE, keyed } from "./system";

export interface Choice extends Listing {
  provider?: string;
  face?: string;
}
export interface Listed {
  is: "segments" | "menu";
  at: string;
  choices: Choice[];
  set: (id: string) => void;
}
export type Control =
  | { is: "switch"; on: boolean; set: (on: boolean) => void }
  | Listed
  | Numbered
  | { is: "key"; at: string | undefined }
  /** The shortcut of something in the menus. `usual` is what it has by itself. */
  | { is: "shortcut"; at: string | null; usual: string | null; takenBy: (key: string) => { name: string; id: string | null } | null; set: (key: string | null) => void }
  | { is: "text"; at: string; hint?: string; isSecret?: boolean; isCode?: boolean; keeps?: boolean; set: (text: string) => void }
  /** A text of several lines, which has the whole row. With `keeps` it counts once the field is left. */
  | { is: "area"; at: string; hint?: string; isCode?: boolean; isLow?: boolean; keeps?: boolean; set: (text: string) => void }
  /** A name with its value, such as a header. `null` takes it out. */
  | { is: "pair"; name: string; value: string; hint: string; isSecret: boolean; isKept: boolean; set: (to: { name?: string; value?: string; isSecret?: boolean } | null) => void };
/** A number that is typed. */
export interface Numbered {
  is: "number";
  at: number | null;
  /** What stands before or after it. */
  unit?: "$" | "pt";
  /** What an empty field means. Without it there is always a number. */
  none?: string;
  from: number;
  to?: number;
  /** What the arrow keys and the buttons add. */
  step: number;
  set: (value: number | null) => void;
}
export interface Row {
  id: string;
  label: string;
  help?: string | undefined;
  /** Why the last change was refused, or what is wrong. */
  bad?: string | undefined;
  /** What more there is to say of it, and what deserves a second look. */
  more?: { text: string; warns?: string | undefined };
  /** What the owner should do about it. */
  warn?: string;
  provider?: string;
  isCode?: boolean;
  /** What else a search finds it by. */
  words?: string;
  /** `text` is a key, drawn as one. */
  isKey?: boolean;
  /** What it runs or connects to, in a line of its own. */
  code?: string | undefined;
  icon?: IconName;
  /** The MCP server that it is about, by the logo of what it is for, or `null` for that of MCP. */
  server?: string | null;
  /** The icon stands for something to look at. */
  isWarning?: boolean;
  /** The workspace that it is about, by its icon. */
  space?: Servo.Workspace;
  text?: string | undefined;
  isTextBad?: boolean;
  control?: Control;
  /** It is decided elsewhere, so it shows its value and can't be changed. */
  isFixed?: boolean;
  /** What its button does: lead to a page, or something of its own. */
  act?: { name: string; go: string } | { name: string; run: () => void };
  /** Whether it is on, beside a control for something else of it. */
  flip?: { on: boolean; set: (on: boolean) => void };
  remove?: () => void;
}
/** A line that adds one more to a list. */
export interface Adding {
  id: string;
  label: string;
  kinds: { id: string; name: string; hint: string }[];
  add: (kind: string, text: string) => void;
}
export interface Group {
  name: string;
  rows: Row[];
  /** What there is to know about all of it, below. */
  note?: string;
  /** It shows how the fonts look. */
  isSample?: boolean;
  adding?: Adding;
}
export interface Page {
  id: PageId;
  name: string;
  /** Its logo stands in the place of an icon. */
  logo?: string;
  icon: IconName;
  /** It begins a new part of the list. */
  isApart?: boolean;
  groups: Group[];
  /** What there is to know about the whole page. */
  foot?: string;
  /** The button beside its title. */
  act?: { name: string; run: () => void };
}
export type PageId = "general" | "look" | "keys" | "notices" | "browser" | "browsers" | "widgets" | "models" | "providers" | "permissions" | "budgets" | "git" | "github" | "agents" | "skills" | "hooks" | "texts" | "plugins" | "mcp" | "storage";
/** What a page is asked for with, and the page it is. One provider's own page is `provider/<name>`. */
export const PAGES: readonly PageId[] = ["general", "look", "keys", "notices", "browser", "browsers", "widgets", "models", "providers", "permissions", "budgets", "git", "github", "agents", "skills", "hooks", "texts", "plugins", "mcp", "storage"];

const RULES: Choice[] = [
  { id: "allow", name: "Allow" }, { id: "ask", name: "Ask" }, { id: "deny", name: "Deny" },
];
const RULE_KINDS: { id: RuleKind; name: string; hint: string }[] = [
  { id: "commands", name: "Command", hint: "git push" },
  { id: "write", name: "Change a file", hint: "migrations/**" },
  { id: "read", name: "Read a file", hint: "~/.ssh/**" },
];
const ABOUT: Record<RuleKind, string | undefined> = {
  commands: undefined, read: "Reading files", write: "Changing files",
};
const NONE = "none";
const RANGES = { size: { from: 11, to: 24 }, codeSize: { from: 9, to: 20 } } as const;

const choices = (names: Record<string, string>): Choice[] =>
  Object.entries(names).map(([id, name]) => ({ id, name }));

/** A number as the menus of limits say it. */
export function amount(value: number): string {
  if (value >= 1e6) return `${Number((value / 1e6).toFixed(2))} million`;
  return value.toLocaleString("en-US");
}

/** The number that `text` writes, such as `$25`, `1,500` or `2.5m`, or `null` for none. */
export function numberIn(text: string): number | null {
  const bare = text.toLowerCase().replace(/[$,\s_]|pt$|px$/g, "");
  const [, digits, by] = /^(\d+\.?\d*|\.\d+)(k|m|million)?$/.exec(bare) ?? [];
  if (!digits) return null;
  return Number((Number(digits) * (by === "k" ? 1e3 : by ? 1e6 : 1)).toFixed(4));
}

/** What was spent from `from` on, a day as `YYYY-MM-DD`, in the units of `cost`, and whether a price is missing. */
export function spent(rows: Servo.UsageRow[], from: string): { cost: number; isPartial: boolean } {
  const counted = rows.filter((it) => it.day >= from);
  return {
    cost: counted.reduce((sum, it) => sum + (it.cost ?? 0), 0),
    isPartial: counted.some((it) => it.cost == null),
  };
}
/** The first days of today, this week, and this month. Servo counts by days of UTC. */
export function since(now: Date): { day: string; week: string; month: string } {
  const day = now.toISOString().slice(0, 10);
  const monday = new Date(`${day}T00:00:00Z`);
  monday.setUTCDate(monday.getUTCDate() - ((monday.getUTCDay() + 6) % 7));
  return { day, week: monday.toISOString().slice(0, 10), month: `${day.slice(0, 7)}-01` };
}

/** What a model is called, by its `provider/model`. */
export function modelName(it: Settings, model: string): string {
  const [provider, ...id] = model.split("/");
  const found = it.offers?.providers.find((one) => one.name === provider)?.models.find((one) => one.id === id.join("/"));
  return found?.display_name ?? (id.join("/") || model);
}
/** The models to choose from, with the one that is set even when no provider lists it. */
export function modelsOf(it: Settings, at: string, first?: Choice): Choice[] {
  const all = choicesOf(it.offers?.providers ?? [], at, (one) => it.called(one.name));
  const other = at && at !== first?.id && !all.some((one) => one.id === at)
    ? [{ id: at, name: modelName(it, at), provider: at.split("/")[0]!, group: it.called(at.split("/")[0]!) }] : [];
  return [...(first ? [first] : []), ...other, ...all];
}

/** The rows of settings in Servo's config. */
export function rowsOf(it: Settings) {
  /** What every one has. */
  const kept = (key: string, label: string, help?: string) => {
    const by = it.decidedBy(key);
    const refusal = it.refusal(key);
    const parts = [help, by ? `Decided by ${by}, so it can’t be changed here` : it.isForNew(key) ? "In new sessions" : undefined];
    return {
      id: key, label, help: parts.filter(Boolean).join(". ") || undefined,
      bad: refusal && inWords(refusal),
      ...(by ? { isFixed: true } : {}),
    };
  };
  const pick = (is: "segments" | "menu", key: string, names: Choice[], or = ""): Control => ({
    is, at: String(it.value(key) ?? or), choices: names, set: (id) => it.set(key, id),
  });
  const flip = (key: string, or: boolean): Control => ({
    is: "switch", on: (it.value(key) ?? or) === true, set: (on) => it.set(key, on),
  });

  const limit = (key: string, label: string, step: number, help?: string): Row => ({
    ...kept(key, label, help),
    control: {
      is: "number", at: (it.value(key) as number | undefined) ?? null, none: "No limit", from: 0, step,
      ...(key.endsWith(".cost") ? { unit: "$" as const } : {}), set: (value) => it.set(key, value),
    },
  });
  return { kept, pick, flip, limit };
}
export type RowsOf = ReturnType<typeof rowsOf>;

/** Every page with what it shows now. */
export function pagesOf(it: Settings, look: Look, prefer: (change: LookChange) => void, now = new Date()): Page[] {
  const as = rowsOf(it);
  const { kept, pick, flip, limit } = as;
  const known = it.offers?.providers ?? [];
  const nameOf = (model: string) => modelName(it, model);
  const models = (at: string, first?: Choice) => modelsOf(it, at, first);
  const role = (key: string, label: string, none: string, help?: string): Row => {
    const at = String(it.value(key) ?? NONE);
    return {
      ...kept(key, label, help),
      control: {
        is: "menu", at, choices: models(at, { id: NONE, name: none }),
        set: (id) => it.set(key, id === NONE ? null : id),
      },
    };
  };

  /** Who checks commands in `Auto`: only some models can, and Servo has one that it takes by itself. */
  const reviewer = (): Row => {
    const own = role("model.permissions", "Checked by", "Chosen by Servo");
    const at = it.value("model.permissions");
    const now = it.reviewers.find((one) => (at ? one.model === at : one.fallback));
    // What Servo says of its own choice is what the model is for, such as "The small model beside yours".
    const titleOf = (one: Servo.ReviewerChoice) => (one.fallback ? nameOf(one.model) : one.title);
    const sees = "the command, your messages and the rules";
    const help = [
      !at && now && `Now ${titleOf(now)}`,
      now?.decides ? `It sees ${sees}, and gives no reason` : `It sees ${sees}, and gives its reason`,
      now?.receives?.length && `They are sent to ${now.receives.join(" and ")}`,
    ].filter(Boolean).join(". ");
    const row = { ...own, ...kept("model.permissions", "Checked by", help) };
    if (!it.reviewers.length || own.control?.is !== "menu") return row;
    const names = it.reviewers.map((one): Choice => ({
      id: one.model, name: titleOf(one), provider: one.model.split("/")[0]!,
      group: one.provider,
    }));
    const other = at && !now ? [{ id: String(at), name: nameOf(String(at)), provider: String(at).split("/")[0]!, group: it.called(String(at).split("/")[0]!) }] : [];
    return { ...row, control: { ...own.control, choices: [own.control.choices[0]!, ...other, ...names] } };
  };

  // General

  const app = it.app;
  const general: Group[] = [
    {
      name: "Starting", rows: [{
        id: "opens", label: "When Servo opens",
        control: {
          is: "segments", at: look.opens ?? "last", choices: choices({ last: "Last session", new: "New session" }),
          set: (id) => prefer({ opens: id === "new" ? "new" : null }),
        },
      }, ...(!it.host.panel ? [] : [{
        id: "bar", label: "Keep in the menu bar", help: "Sessions go on when the last window closes either way",
        control: { is: "switch", on: look.bar !== false, set: (on) => prefer({ bar: on ? null : false }) },
      } satisfies Row])],
    },
    {
      name: "Sessions", rows: [{
        id: "terminal", label: "Show terminal sessions", help: "Those started in a terminal, in the projects you opened here",
        control: { is: "switch", on: !!look.terminal, set: (on) => prefer({ terminal: on || null }) },
      }],
    },
    {
      name: "Messages", rows: [{
        ...kept("tui.submit_while_running", keyed("Return while a turn runs"), keyed("⌘Return does the other one")),
        control: pick("segments", "tui.submit_while_running", choices({ queue: "Queues", steer: "Steers" }), "steer"),
      }, {
        id: "tips", label: "Show a tip in a new session",
        control: { is: "switch", on: look.tips !== false, set: (on) => prefer({ tips: on ? null : false }) },
      }],
    },
    {
      name: "Conversation", rows: !app ? [] : [
        {
          ...kept("app.transcript_verbosity", "Finished work", "Thoughts and commands next to each other become one line"),
          control: {
            is: "segments", at: app.transcript_verbosity, choices: choices({ condensed: "Folded", full: "Full" }),
            set: (id) => it.setApp("transcript_verbosity", id as Servo.TranscriptVerbosity),
          },
        },
        {
          ...kept("app.bash_verbosity", "Commands", "What shows of one without a click"),
          control: {
            is: "segments", at: app.bash_verbosity,
            choices: choices({ description: "Description", command: "Command", output: "Output" }),
            set: (id) => it.setApp("bash_verbosity", id as Servo.CommandLevel),
          },
        },
      ],
    },
    {
      name: "This app",
      rows: it.server.state.is === "ready"
        ? [{ id: "version", label: "Servo", text: `Version ${it.server.state.welcome.version}` }] : [],
    },
  ];

  // Appearance

  const font = (kind: "text" | "code", name: "font" | "mono", label: string, help?: string): Row => {
    const own = OWN_FONT[kind];
    const all = [...new Set([...SYSTEM_FONTS[kind], ...it.fonts[kind]])]
      .filter((one) => one !== own).sort((a, b) => a.localeCompare(b));
    const at = look[name] ?? own;
    // One that was removed from the Mac is still what is set.
    if (at !== own && !all.includes(at)) all.unshift(at);
    return {
      id: name, label, help,
      control: {
        is: "menu", at, set: (id) => prefer({ [name]: id === own ? null : id }),
        choices: [
          { id: own, name: own, group: "Comes with Servo", face: faceOf(own, kind) },
          ...all.map((one) => ({ id: one, name: one, group: `On ${HERE}`, face: faceOf(one, kind) })),
        ],
      },
    };
  };
  const size = (name: "size" | "codeSize", label: string, help?: string): Row => ({
    id: name, label, help,
    control: {
      is: "number", unit: "pt", ...RANGES[name], step: 1, at: Number(((look[name] ?? 1) * POINTS[name]).toFixed(1)),
      set: (points) => prefer({ [name]: points === null || points === POINTS[name] ? null : points / POINTS[name] }),
    },
  });
  const appearance: Group[] = [
    ...themeRows(it, look, prefer),
    {
      name: "Fonts", isSample: true, rows: [
        font("text", "font", "Text"), size("size", "Text size"),
        font("code", "mono", "Code", "Lists fixed-width fonts only"), size("codeSize", "Code size", "In files, changes and commands"),
      ],
    },
    {
      name: "Message field", rows: [{
        id: "lights", label: "Lights on its edge", help: "They move while there is text, and faster while Servo works",
        control: {
          is: "segments", at: look.lights, choices: choices({ none: "None", monotone: "Monotone", rainbow: "Rainbow" }),
          set: (id) => prefer({ lights: id as Look["lights"] }),
        },
      }],
    },
    {
      name: "Files", rows: [{
        id: "markdown", label: "Markdown files", help: "How a file opens. You can always switch",
        control: {
          is: "segments", at: look.markdown ?? "formatted", choices: choices({ formatted: "Formatted", source: "Source" }),
          set: (id) => prefer({ markdown: id === "source" ? "source" : null }),
        },
      }],
    },
    {
      name: "Layout", rows: [{
        id: "tree", label: "File tree", help: "Where the files stand in the side panel",
        control: {
          is: "segments", at: look.tree ?? "right", choices: choices({ left: "Left", right: "Right", above: "Above" }),
          set: (id) => prefer({ tree: id === "right" ? null : (id as Look["tree"]) }),
        },
      }, {
        id: "icons", label: "Project icons and colors",
        control: { is: "switch", on: look.icons !== false, set: (on) => prefer({ icons: on ? null : false }) },
      }],
    },
  ];

  // Shortcuts

  const keys: Group[] = !it.host.panel ? [] : [
    {
      name: "In every app", rows: [{
        id: "quick", label: "Quick window", help: "A small window to start or message a session",
        control: { is: "key", at: look.quick },
      }],
    },
    ...ACTIONS.map((group): Group => ({
      name: group.name, rows: group.actions.map((one): Row => ({
        id: `key ${one.id}`, label: one.name, words: shownKey(look, one.id),
        control: {
          is: "shortcut", at: keyFor(look, one.id), usual: one.usual ?? null, takenBy: (key) => holderOf(look, key, one.id),
          set: (key) => prefer({ keys: withKey(look, one.id, key) }),
        },
      })),
    })),
    { name: "Message field", rows: IN_FIELD.map(([label, text]) => ({ id: `field ${label}`, label, text, isKey: true })), note: "These can’t be changed." },
  ];

  // Notifications

  const EVENTS = ["needs_you", "error", "finished"];
  const told = (it.value("tui.notifications.on") ?? EVENTS) as string[];
  const event = (name: string, label: string): Row => ({
    ...kept("tui.notifications.on", label), id: `tell-${name}`,
    control: {
      is: "switch", on: told.includes(name),
      set: (on) => it.set("tui.notifications.on", EVENTS.filter((one) => (one === name ? on : told.includes(one)))),
    },
  });
  const notices: Group[] = [
    ...(it.notices === "off" || it.notices === "unasked" ? [{
      name: "", rows: [{
        id: "notices", label: it.notices === "off" ? "Notifications are off for Servo" : "Notifications are not on yet",
        help: it.notices === "off" ? "macOS decides that, in its own settings" : "macOS asks you once",
        act: it.notices === "off" ? { name: "Open System Settings", run: () => it.host.noticeSettings() } : { name: "Turn on", run: () => void it.allowNotices() },
      }],
    }] : []),
    ...(it.notices === null && it.host.tellsLittle ? [{
      name: "", rows: [{ id: "notices", label: "Nothing shows notifications on this computer", help: "The desktop has no service for them" }],
    }] : []),
    {
      name: "Tell me when", rows: [
        event("needs_you", "A session needs an answer"), event("finished", "A session finishes"), event("error", "A session fails"),
      ],
    },
    ...(it.host.panel ? [{
      name: "In the Dock", rows: [{
        id: "badge", label: "Show how many sessions need an answer", help: "As a number on the icon of Servo",
        control: { is: "switch", on: look.badge !== false, set: (on) => prefer({ badge: on ? null : false }) },
      } satisfies Row],
    }] : []),
    ...(it.notices && !it.host.tellsLittle ? [{
      name: "In the notification", rows: [{
        id: "previews", label: "Show the question or command", help: "Off, it shows only the session’s name",
        control: { is: "switch", on: look.previews !== false, set: (on) => prefer({ previews: on ? null : false }) },
      } satisfies Row],
    }] : []),
  ];

  // Browsers

  const browsers = it.browsers ? browserGroups(it.browsers) : null;

  // Models

  const chosen = String((it.decidedBy("model.default") ? it.value("model.default") : it.offers?.default) ?? "");
  const model = known.flatMap((one) => one.models.map((each) => ({ name: `${one.name}/${each.id}`, each })))
    .find((one) => one.name === chosen)?.each;
  const backups = (it.value("model.backup") ?? []) as string[];
  const backup = backups[0] ?? NONE;
  const modelRows: Group[] = [
    {
      name: "Used for", rows: [
        {
          ...kept("model.default", "New sessions"), help: it.decidedBy("model.default") && kept("model.default", "").help,
          control: { is: "menu", at: chosen, choices: models(chosen), set: (id) => it.setModel(id) },
        },
        ...(model?.efforts?.length ? [{
          id: "effort", label: "Effort",
          control: {
            is: "menu" as const, at: model.effort ?? "", choices: model.efforts.map((one) => ({ id: one, name: effortName(one) })),
            set: (id: string) => it.setModel(chosen, id),
          },
        }] : []),
        {
          ...kept("model.backup", "When it doesn’t answer", backups.length > 1 ? `Then ${backups.slice(1).map(nameOf).join(", ")}` : undefined),
          control: {
            is: "menu", at: backup, choices: models(backup, { id: NONE, name: "No backup" }),
            set: (id) => it.set("model.backup", id === NONE ? null : [id]),
          },
        },
        role("model.summarizer", "Titles and summaries", "Same model"),
      ],
    },
    {
      name: "Context", rows: [{
        ...kept("compaction.auto", "Compact by itself when nearly full"), control: flip("compaction.auto", false),
      }],
    },
  ];

  // Providers

  const refused = it.refusal("providers");
  const providers: Group[] = [{
    name: "", rows: [
      ...(it.providers ?? []).map((one): Row => {
        const offers = known.find((each) => each.name === one.name);
        const state = stateOf(one, offers);
        const count = offers ? usable(offers).length : 0;
        // The address says something only where it is not the provider's own.
        const at = one.preset && !/localhost|127\.0\.0\.1/.test(one.base_url ?? "") ? undefined : hostOf(one.base_url);
        return {
          id: `provider/${one.name}`, label: it.called(one.name), provider: one.preset ?? one.name,
          help: state.why ?? [at, count ? `${amount(count)} ${count === 1 ? "model" : "models"}` : undefined].filter(Boolean).join(", "),
          text: state.text, isTextBad: state.isBad, act: { name: state.isKey ? "Fix" : "Edit", go: `provider/${one.name}` },
        };
      }),
      {
        id: "provider/", icon: "plus", label: it.providers?.length ? "Another provider" : "A provider", act: { name: "Add", go: "provider/" },
        bad: refused && inWords(refused),
      },
    ],
  }];

  // Permissions

  const mode = String(it.value("permissions.mode") ?? "auto");
  // While no mode is set, hosts that are listed limit the network, whatever the default says.
  const hasHosts = ["allow", "deny"].some((list) => (it.value(`sandbox.network.${list}`) as string[] | undefined)?.length);
  const hasMode = it.own("sandbox.network.mode") !== undefined || it.decidedBy("sandbox.network.mode") !== undefined;
  const network = String(hasMode ? it.value("sandbox.network.mode") : hasHosts ? "allowlist" : "open");
  const isConfined = it.value("sandbox.mode") !== NONE;
  const permissions: Group[] = [
    {
      name: "Commands that no rule covers", rows: [{
        ...kept("permissions.mode", "Mode", MODES.find(([id]) => id === mode)?.[3].replace(/\.$/, "")),
        control: pick("segments", "permissions.mode", MODES.map(([id, name]) => ({ id, name })), "auto"),
      }],
    },
    {
      name: "Auto", rows: [
        reviewer(),
        {
          ...kept("permissions.read_only_commands", "Skip the check for commands that only read", "Manual doesn’t ask about them either"),
          control: flip("permissions.read_only_commands", true),
        },
      ],
    },
    {
      name: "Rules",
      rows: [
        ...it.rules.map(({ kind, glob, rule }): Row => ({
          id: `${kind} ${glob}`, label: glob, isCode: true, help: ABOUT[kind],
          control: { is: "segments", at: rule, choices: RULES, set: (id) => it.setRule(kind, glob, id as Rule) },
          remove: () => it.setRule(kind, glob, null),
        })),
        ...(["permissions.commands", "permissions.files"] as const).filter((key) => it.refusal(key))
          .map((key) => ({ ...kept(key, "The last rule wasn’t saved") })),
      ],
      adding: {
        id: "rule", label: it.rules.length ? "Another command or file" : "A command or file", kinds: RULE_KINDS,
        add: (kind, glob) => it.setRule(kind as RuleKind, glob, "ask"),
      },
    },
    {
      name: "Sandbox", rows: [
        {
          ...kept("sandbox.mode", "Run commands in the sandbox", "They can write only to the project and package caches"),
          control: { is: "switch", on: isConfined, set: (on) => it.set("sandbox.mode", on ? null : NONE) },
        },
        ...(isConfined ? [{
          ...kept("sandbox.network.mode", "Network"),
          control: {
            is: "segments" as const, at: network === "deny" ? "off" : network,
            choices: choices({ off: "None", allowlist: "Some hosts", open: "Open" }),
            set: (id: string) => it.set("sandbox.network.mode", id),
          },
        }] : []),
      ],
    },
    ...(isConfined && network === "allowlist" ? [{
      name: "Hosts that commands can reach",
      rows: [
        ...it.hosts.map((host): Row => ({
          id: `host ${host}`, label: host, isCode: true, remove: () => it.setHosts(it.hosts.filter((one) => one !== host)),
        })),
        ...(it.refusal("sandbox.network.allow") ? [kept("sandbox.network.allow", "The last host wasn’t saved")] : []),
      ],
      adding: {
        id: "host", label: it.hosts.length ? "Another host" : "A host",
        kinds: [{ id: "host", name: "Host", hint: "*.example.com" }],
        add: (_: string, host: string) => it.setHosts([...it.hosts, host]),
      },
    }] : []),
  ];

  // Budgets

  const days = since(now);
  const sum = (id: string, label: string, from: string): Row => {
    const all = it.usage && spent(it.usage.rows ?? [], from);
    return {
      id, label, text: all ? cost(all.cost) : "…",
      help: all?.isPartial ? "Without models whose price isn’t known" : undefined,
    };
  };
  const budgets: Group[] = [
    {
      name: "Spent", rows: [
        sum("today", "Today", days.day), sum("week", "This week", days.week), sum("month", "This month", days.month),
      ],
    },
    {
      name: "Stop a session at", rows: [
        limit("budgeting.limits.cost", "Cost", 5, "Its agents count too"),
        limit("budgeting.limits.tokens", "Tokens", 1e6),
        limit("budgeting.limits.requests", "Requests to the model", 50),
        limit("budgeting.limits.turns", "Turns", 10),
      ],
    },
    {
      name: "", rows: [{
        ...kept("budgeting.predictive_stopping", "Stop before a request that would go over", "Off, it stops after the limit is reached"),
        control: flip("budgeting.predictive_stopping", true),
      }],
    },
  ];

  return [
    { id: "general", name: "General", icon: "settings", groups: general },
    { id: "look", name: "Appearance", icon: "palette", groups: appearance },
    ...(keys.length ? [{
      id: "keys", name: "Shortcuts", icon: "command", groups: keys,
      ...(look.keys ? { act: { name: "Reset all", run: () => prefer({ keys: null }) } } : {}),
    } satisfies Page] : []),
    { id: "notices", name: "Notifications", icon: "bell", groups: notices },
    ...(it.profiles ? [{ id: "browser", name: "Browser", icon: "globe", groups: browserPage(it, look, prefer) } satisfies Page] : []),
    ...(browsers ? [{ id: "browsers", name: "Browsers", icon: "globe", groups: browsers } satisfies Page] : []),
    {
      id: "widgets", name: "Widgets", icon: "widget", groups: widgetsPage(it),
      foot: "A widget runs in the sandbox. It can’t answer permission questions, read keys, or send a message for you.",
      ...(it.widgets.all?.unavailable == null ? { act: { name: "New widget", run: () => it.host.writeMessage("/widgets new ") } } : {}),
    },
    { id: "models", name: "Models", icon: "graph-star", isApart: true, groups: modelRows },
    { id: "providers", name: "Providers", icon: "route-arrow-right", groups: providers },
    { id: "permissions", name: "Permissions", icon: "check-check", groups: permissions },
    { id: "budgets", name: "Budgets", icon: "gauge", groups: budgets },
    { id: "git", name: "Git", icon: "git-branch", groups: gitPage(it, as) },
    // The page itself is drawn by hand. This is what a search finds.
    {
      id: "github", name: "GitHub", icon: "settings", logo: "GitHub",
      groups: [{ name: "", rows: [{ id: "github", label: "Account", help: "Sign in, and which repositories Servo can see", act: { name: "Show", go: "github" } }] }],
    },
    { id: "agents", name: "Agents", icon: "bot", isApart: true, groups: agentsPage(it, as) },
    { id: "skills", name: "Skills", icon: "scroll-text", groups: skillsPage(it) },
    { id: "hooks", name: "Hooks", icon: "square-arrow-right-exit", groups: hooksPage(it) },
    { id: "texts", name: "Instructions", icon: "files", groups: textsPage(it, as) },
    { id: "plugins", name: "Plugins", icon: "toy-brick", groups: pluginsPage(it, as) },
    { id: "mcp", name: "MCP servers", icon: "cpu", logo: "MCP", groups: serversPage(it) },
    { id: "storage", name: "Storage", icon: "hard-drive", isApart: true, groups: storagePage(it, as) },
  ];
}

/** One project's own page of the browser is this and its root. */
export const BROWSER_OF = "browser/";

const counted = (n: number, one: string, more: string) => `${n} ${n === 1 ? one : more}`;
const day = (at: string) => {
  const date = new Date(at);
  const isThisYear = date.getFullYear() === new Date().getFullYear();
  return date.toLocaleDateString("en-US", { month: "short", day: "numeric", ...(isThisYear ? {} : { year: "numeric" }) });
};

/** What a widget shows, such as `Line and page`. Where its line stands is in the menu beside that. */
const kindsOf = (shows: string) => {
  const kinds = ["line", "entry", "page"].filter((it) => new RegExp(`\\ban? ${it}\\b`, "iu").test(shows));
  return kinds.length ? capital(kinds.join(" and ")) : shows;
};

/** The owner's widgets: what each is for and may do, whether it is on, and where its line stands. */
function widgetsPage({ widgets }: Settings): Group[] {
  const { all, problem } = widgets;
  if (!all) return problem ? [{ name: "", rows: [{ id: "widgets", label: "Widgets", bad: inWords(problem) }] }] : [];
  const rows = all.widgets.map((one): Row => {
    const refusal = widgets.refusal(one.name);
    const fact = (name: string) => one.facts?.find((it): it is Servo.QuestionLineField => it.type === "field" && it.name === name);
    const [shows, reads, reaches] = [fact("Shows"), fact("Reads"), fact("Reaches")];
    const small = (text: string) => (/^[A-Z][a-z ]/.test(text) ? text[0]!.toLowerCase() + text.slice(1) : text);
    const row: Row = {
      id: `widget ${one.name}`, label: spelled(one.name), help: one.about ? spelled(one.about) : undefined,
      bad: (refusal && inWords(refusal)) ?? (one.problem ? inWords({ message: "Its files can’t be used", hint: sentence(spelled(one.problem).replaceAll("`", "")) }) : undefined),
      ...(shows && reads && reaches ? {
        more: {
          text: `${kindsOf(spelled(shows.value))}. Reads: ${small(spelled(reads.value))}${one.without_messages ? ", but not your messages" : ""}. ${reaches.warns ? "" : "Reaches no site"}`,
          warns: reaches.warns ? `Reaches ${spelled(reaches.value)}` : undefined,
        },
      } : {}),
      remove: () => widgets.asksToRemove(one.name),
    };
    if (one.place != null)
      row.control = {
        is: "menu", at: one.place, choices: PLACES.map(([id, name]) => ({ id, name })), set: (id) => widgets.set({ name: one.name, place: id as Servo.WidgetPlace }),
      };
    const look = { name: "Look at it", run: () => widgets.looksAt(one.name) };
    switch (one.state) {
      case "on":
      case "off": return { ...row, flip: { on: one.state === "on", set: (on) => widgets.set({ name: one.name, on }) } };
      case "changed": return { ...row, act: look, warn: "Its files changed, so it is off until you look at it again" };
      case "new": return { ...row, act: look, warn: "It is off until you look at it" };
      default: return row;
    }
  });
  return [
    ...(all.unavailable == null ? [] : [{
      name: "", rows: [{ id: "widgets off", label: "No widget can run on this computer", help: sentence(spelled(all.unavailable)), icon: "triangle-alert", isWarning: true }],
    } satisfies Group]),
    { name: "Your widgets", rows: rows.length ? rows : [{ id: "widgets none", label: "No widgets yet", help: "Say what you want to see, and Servo makes one" }] },
  ];
}

/** The browser of the app: whether there is one, what each project has in it, and how old it is. */
function browserPage(it: Settings, look: Look, prefer: (change: LookChange) => void): Group[] {
  const profiles = it.profiles!;
  const isOn = look.browser !== false;
  const first: Group = {
    name: "", rows: [{
      id: "browser", label: "Browser", help: "For looking at pages, and for Servo to use them",
      control: { is: "switch", on: isOn, set: (on) => prefer({ browser: on ? null : false }) },
    }],
  };
  if (!isOn) return [first];
  const projects = it.spaces.map((space): Row => {
    const own = profiles.of(space.root);
    const sites = own ? (own.sites ?? []).length + (own.config ?? []).filter((one) => one.is_allowed).length : 0;
    const cookies = own ? profiles.cookies(own).length : 0;
    const has = [
      sites && counted(sites, "site allowed", "sites allowed"), cookies && counted(cookies, "site with cookies", "sites with cookies"),
    ].filter(Boolean).join(", ");
    return {
      id: `browser of ${space.root}`, label: space.name, space, help: !own ? undefined : has || (own.bytes ? "Only its cache" : "Empty"),
      text: own?.bytes ? sized(own.bytes) : undefined, act: { name: "Show", go: BROWSER_OF + space.root },
    };
  });
  const days = daysOld();
  return [
    first,
    { name: "Projects", rows: projects },
    {
      name: "Version", rows: [{
        id: "chromium", label: `Chromium ${CHROMIUM.major}`,
        help: `${counted(days, "day", "days")} old. ${isOld() ? "A new version of Servo brings a newer one" : "It is updated together with Servo"}`,
        ...(isOld() ? { icon: "newer", isWarning: true } : {}),
      }],
    },
  ];
}

/** What the browser has of the project at `root`. */
export function browserOf(it: Settings, root: string, clears: () => void): Group[] {
  const profiles = it.profiles!;
  const own = profiles.of(root);
  if (!own) return [];
  const { sites = [], config = [], bytes } = own;
  const problem = profiles.problems.get(root);
  const may: Row[] = [
    ...sites.map((one): Row => ({
      id: `may ${one.site}`, label: spelled(one.site), icon: "globe", help: one.since ? `Since ${day(one.since)}` : undefined,
      act: { name: "Remove", run: () => void profiles.forget(own, one.site) },
    })),
    ...config.map((one): Row => ({
      id: `set ${one.site} ${one.file}`, label: spelled(one.site), icon: one.is_allowed ? "globe" : "noentry",
      help: `Set in ${spelled(short(one.file))}`, text: one.is_allowed ? "Always" : "Never",
    })),
  ];
  const cookies = profiles.cookies(own).map((host): Row => ({
    id: `has ${host}`, label: spelled(host), icon: "cookie", act: { name: "Clear", run: () => void profiles.clearSite(own, host) },
  }));
  return [
    {
      name: "Servo may open",
      rows: may.length ? may : [{ id: "may none", label: "No sites yet", help: "Servo asks before it opens one. A session’s own servers are always open to it" }],
    },
    { name: "Cookies and sign-ins", rows: cookies.length ? cookies : [{ id: "has none", label: "None" }] },
    {
      name: "", rows: bytes || problem ? [{
        id: "clear", label: "Clear everything", help: `Cookies, sign-ins and the cache, ${sized(bytes)} together`, bad: problem && inWords(problem),
        act: { name: "Clear…", run: clears },
      }] : [],
    },
  ];
}

/** Who is signed in to the web interface, and how another one gets in. */
export function browserGroups(it: Browsers): Group[] {
  const { now, link, problem } = it;
  if (!now) return problem ? [{ name: "", rows: [{ id: "browsers", label: "Signed in", bad: problem.message }] }] : [];
  const [address, code] = link?.split("/#") ?? [];
  const has = now.browsers.some((one) => one.is_own && one.has_passkey);
  return [
    {
      name: "Signed in", note: "Forgetting a browser also signs out those that it let in.",
      rows: now.browsers.map((one) => ({
        id: `browser/${one.id}`, label: one.name, icon: "app-window",
        help: [hostOf(one.address), one.is_here ? "now" : ago(one.seen * 1000).replace(/\d+.$/, "$& ago"), one.by && `let in by ${one.by}`, one.has_passkey && "with a passkey"].filter(Boolean).join(", "),
        ...(one.is_own ? { text: "This browser" } : { act: { name: "Forget", run: () => void it.forget(one.id) } }),
      })),
    },
    ...(it.canHavePasskey ? [{
      name: "Passkey",
      rows: [{
        id: "passkey", label: has ? "This browser has a passkey" : "No passkey in this browser", icon: "key-round" as const, bad: it.noPasskey?.message,
        help: has ? "Asked after 12 hours away" : "Your fingerprint, face or security key, asked after 12 hours away",
        act: { name: has ? "Remove" : "Add", run: () => void it.flipPasskey() },
      }],
    }] : []),
    {
      name: "Another browser",
      rows: [
        {
          id: "link", label: "Link for another browser", help: "Works once, for 5 minutes", bad: problem?.message,
          act: { name: link ? "Hide link" : "Show link", run: () => void it.asksLink() },
        },
        ...(link ? [{
          id: "code", label: link, isCode: true,
          help: `Or open ${hostOf(address)} there and type ${code}. Only one browser can use it. Show it to nobody else.`,
        }] : []),
      ],
    },
    {
      name: "Access password",
      rows: [{
        id: "password", label: now.password ? "Set" : "Not set", icon: "lock-keyhole",
        help: "Asked after a new link, and after 12 hours away. Change it with servo web password",
      }],
    },
  ];
}

const hostOf = (url: string | undefined) => {
  try {
    return url && new URL(url).host;
  } catch {
    return url;
  }
};

/** Whether a provider can be used, and what the owner can do about it when not. */
function stateOf(it: Servo.ConfiguredProvider, offers: Servo.ProviderOffers | undefined): {
  text?: string; why?: string; isBad: boolean; isKey?: boolean;
} {
  const state = offers?.state.is;
  if (it.key_missing || state === "key_missing") return { text: "Needs a key", why: "Its key wasn’t found", isBad: true, isKey: true };
  switch (state) {
    case undefined: return { isBad: false };
    case "key_refused": return { text: "Needs a key", why: "The key was refused", isBad: true, isKey: true };
    case "not_running": return { text: "Not running", isBad: true };
    case "unreachable": return { text: "Not reachable", why: (offers!.state as Servo.OffersStateUnreachable).why, isBad: true };
    case "listed": return { text: "Connected", isBad: false };
    // It lists no models, so nothing was asked with its key yet.
    default: return { text: "Set up", isBad: false };
  }
}

/** The groups in which something matches, of every page, each with its page's name. */
export function found(pages: Page[], text: string): Group[] {
  const wanted = text.trim().toLowerCase();
  return pages.flatMap((page) =>
    page.groups.map((group) => ({
      name: group.name ? `${page.name}: ${group.name.toLowerCase()}` : page.name,
      rows: group.rows.filter((row) => `${row.label} ${row.help ?? ""} ${row.words ?? ""} ${group.name}`.toLowerCase().includes(wanted)),
    })).filter((group) => group.rows.length));
}
