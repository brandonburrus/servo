import type * as Servo from "servo-protocol";
import type { PullMark, PullState } from "./pulls";

/** What the sidebar shows: the sessions that call the owner, those they pinned, and the others in groups. */

export type Mark = "needsYou" | "working" | "finished" | "failed" | "paused";
/** How Servo's fixed lines begin for what needs the owner. */
export const NEED = "Needs you: ";
export const GOAL = `${NEED}the goal needs input`;
/** What stops something and asks nothing, so that the session itself does not wait. */
const PAUSES = [GOAL, `${NEED}Auto-Merge is paused`];
/** Those that call the owner: what waits for an answer, and what stopped. */
const CALLS: (Mark | undefined)[] = ["needsYou", "failed", "paused"];
export type State = "needsYou" | "working" | "finished" | "idle";
export const STATES: Record<State, string> = {
  needsYou: "Needs you", working: "Working", finished: "Finished", idle: "Idle",
};
/** Where a session was started, or goes on. */
export type From = "app" | "terminal" | "automation";

/** The pages that the owner can pin to the bottom of the sidebar, in the order that they have there and in its menu. */
export const FOOT = ["automations", "workflows", "memory", "reflection", "usage"] as const;
export type FootPage = (typeof FOOT)[number];

/** How the owner has the sidebar. It belongs to the app, not to Servo. */
export interface View {
  group: "workspace" | "status" | "none";
  sort: "used" | "name" | "status" | "pull";
  /** What each row says beside its name. */
  repository: boolean;
  branch: boolean;
  time: boolean;
  archived: boolean;
  /** What a session has to be to be shown. Without any, all are. */
  states: State[];
  branches: string[];
  from: From[];
  /** Of the pull request of its branch. */
  pulls: (PullState | "none")[];
}
export const VIEW: View = {
  group: "workspace", sort: "used", repository: false, branch: false, time: false, archived: false,
  states: [], branches: [], from: [], pulls: [],
};
export const isFiltered = (view: View) => view.states.length + view.branches.length + view.from.length + view.pulls.length > 0;

export interface Item {
  id: Servo.SessionId;
  name: string;
  mark?: Mark;
  /** What it asks, while it needs the owner. */
  line?: string | undefined;
  used: number;
  /** Since when it is as it is, while it runs. */
  since?: number;
  root: string;
  state: State;
  branch: string | null;
  from: From;
  /** The newest one of its branch. */
  pull: (PullMark & { isMerging: boolean }) | null;
  isPinned: boolean;
  isArchived: boolean;
}

export interface Group {
  root: string;
  name: string;
  /** What the owner chose for it, by the names that Servo has. */
  icon: string | null;
  color: string | null;
  isMissing: boolean;
  items: Item[];
  /** How many more there are than `items` has. */
  more: number;
  /** How many of its sessions are not here, because they wait for the owner. */
  waiting: number;
  /** Nothing in it is what the owner looks for. */
  isOff: boolean;
}

/** Sessions of every workspace under one heading, when they aren't grouped by workspace. */
export interface Section {
  id: State | "all";
  name: string;
  items: Item[];
  more: number;
}

export interface Lists {
  waiting: Item[];
  pinned: Item[];
  /** The sessions without a project. They stand apart however the others are grouped. */
  chats: Group;
  /** Every workspace. They have their sessions when these are grouped by workspace. */
  groups: Group[];
  sections: Section[];
}

export const itemsOf = (lists: Lists): Item[] =>
  [lists.waiting, lists.pinned, lists.chats.items, ...lists.groups.map((it) => it.items), ...lists.sections.map((it) => it.items)].flat();

/** How many sessions of a workspace are shown before the owner asks for the rest, and of all together. */
export const SHOWN = 10;
export const SHOWN_IN_ALL = 40;

export const nameOf = (root: string) => root.split("/").findLast(Boolean) ?? root;
/** What stands for the project of a chat, which has none: each one works in a folder of its own. A project has a whole path. */
export const CHATS = "chats";
export const CHATS_SPACE = { name: "Chats", root: CHATS, icon: CHATS, color: null } as const satisfies Servo.Workspace;
export const NO_CHATS: Group = { ...CHATS_SPACE, isMissing: false, items: [], more: 0, waiting: 0, isOff: false };
export const rootOf = (row: Servo.SessionRow) => (row.chat ? CHATS : (row.root ?? row.cwd));

/** An automation that failed says so on its own page, since the next run may come soon. */
export const calls = (it: Item) => CALLS.includes(it.mark) && !(it.mark === "failed" && it.from === "automation");
/** The latest first. */
export const byUse = (a: Item, b: Item) => b.used - a.used || (a.id < b.id ? 1 : -1);
const RANK: State[] = ["needsYou", "working", "finished", "idle"];
/** Those that something is still to be done for come first. */
const PULLS: View["pulls"] = ["open", "draft", "merged", "closed", "none"];
const stateOf = (it: Item): View["pulls"][number] => (it.pull && PULLS.includes(it.pull.state as PullState) ? (it.pull.state as PullState) : "none");
const ORDERS: Record<View["sort"], (a: Item, b: Item) => number> = {
  used: byUse,
  name: (a, b) => a.name.localeCompare(b.name) || byUse(a, b),
  status: (a, b) => RANK.indexOf(a.state) - RANK.indexOf(b.state) || byUse(a, b),
  pull: (a, b) => PULLS.indexOf(stateOf(a)) - PULLS.indexOf(stateOf(b)) || byUse(a, b),
};

/** What is known of the sessions beside their rows. */
export interface Known {
  seen: Map<string, number>;
  inView: Set<string>;
  /** The ones that go on in the app. */
  own?: Set<string>;
  pullOf?: (row: Servo.SessionRow) => Item["pull"];
}

export function listsOf(
  rows: Iterable<Servo.SessionRow>,
  workspaces: Servo.Workspace[],
  now: Known & {
    whole: Set<string>;
    view?: View;
    /** What is typed into the search of the sidebar. */
    sought?: string;
    /** The sessions that waited when the pointer came. No other row goes there or leaves. */
    held?: Set<string> | undefined;
  },
): Lists {
  const view = now.view ?? VIEW;
  const words = wordsOf(now.sought ?? "");
  const callOf = (root: string) => (root === CHATS ? CHATS_SPACE : workspaces.find((it) => it.root === root))?.name ?? nameOf(root);
  const names = (...all: string[]) => {
    const text = all.join(" ").toLowerCase();
    return words.every((it) => text.includes(it));
  };
  const byRoot = new Map<string, Item[]>([[CHATS, []]]);
  for (const it of workspaces) byRoot.set(it.root, []);
  for (const row of rows) {
    if (isAgent(row) || (row.archived && !view.archived)) continue;
    const item = itemOf(row, now);
    if (words.length && !names(item.name, callOf(item.root))) continue;
    const all = byRoot.get(item.root);
    if (all) all.push(item);
    else byRoot.set(item.root, [item]);
  }
  const waits = (it: Item) => now.held?.has(it.id) ?? calls(it);
  const fits = (it: Item) => {
    const has = <T>(chosen: T[], value: T | null) => !chosen.length || (value !== null && chosen.includes(value));
    return has(view.states, it.state) && has(view.branches, it.branch) && has(view.from, it.from) && has(view.pulls, stateOf(it));
  };
  const order = ORDERS[view.sort];
  const cut = (all: Item[], key: string, most: number) => {
    const latest = all.sort(byUse);
    const shown = now.whole.has(key) ? latest : firstOf(latest, most);
    return { items: [...shown].sort(order), more: all.length - shown.length };
  };
  const waiting: Item[] = [];
  const pinned: Item[] = [];
  const others: Item[] = [];
  const made = [...byRoot].map(([root, all]) => {
    const calm = all.filter((it) => !waits(it));
    const pins = calm.filter((it) => it.isPinned);
    const rest = calm.filter((it) => !it.isPinned && fits(it));
    waiting.push(...all.filter(waits));
    pinned.push(...pins.filter(fits));
    const isChats = root === CHATS;
    if (!isChats) others.push(...rest);
    const known: Servo.Workspace | undefined = isChats ? CHATS_SPACE : workspaces.find((it) => it.root === root);
    const group: Group = {
      root, name: callOf(root), icon: known?.icon ?? null,
      color: known?.color ?? null, isMissing: known?.missing ?? false,
      ...(isChats || view.group === "workspace" ? cut(rest, root, SHOWN) : { items: [], more: 0 }),
      waiting: all.filter((it) => waits(it) && it.mark === "needsYou").length, 
      isOff: !rest.length && (words.length ? isFiltered(view) || !names(callOf(root)) : isFiltered(view)),
    };
    return { group, used: all.reduce((latest, it) => Math.max(latest, it.used), -Infinity) };
  });
  // What waits for an answer comes before what stopped.
  const stopped = (it: Item) => Number(it.mark !== "needsYou");
  waiting.sort((a, b) => stopped(a) - stopped(b) || (a.since ?? a.used) - (b.since ?? b.used) || (a.id < b.id ? -1 : 1));
  const chats = made.find((it) => it.group.root === CHATS)!.group;
  const groups = made.filter((it) => it.group !== chats);
  groups.sort((a, b) => (a.used === b.used ? (a.group.root < b.group.root ? -1 : 1) : b.used - a.used));
  const section = (id: Section["id"], name: string, all: Item[]): Section => ({ id, name, ...cut(all, id, SHOWN_IN_ALL) });
  const sections =
    view.group === "workspace" ? []
    : view.group === "none" ? [section("all", "", others)]
    : RANK.map((state) => section(state, STATES[state], others.filter((it) => it.state === state))).filter((it) => it.items.length);
  return { waiting, pinned: pinned.sort(order), chats, groups: groups.map((it) => it.group), sections };
}

/** The words that are looked for. Each has to be in the name of a session or of its project. */
export const wordsOf = (text: string) => text.toLowerCase().split(/\s+/).filter(Boolean);

/** An agent's session is part of the one that started it. */
export const isAgent = (row: Servo.SessionRow) => row.parent_id != null || !!row.depth;

/** The latest ones, with those that work or need the owner always among them. */
function firstOf(items: Item[], most: number): Item[] {
  if (items.length <= most) return items;
  const isBusy = (it: Item) => it.mark === "needsYou" || it.mark === "working";
  let room = Math.max(most - items.filter(isBusy).length, 0);
  return items.filter((it) => isBusy(it) || room-- > 0);
}

export function itemOf(row: Servo.SessionRow, known: Known): Item {
  const item: Item = {
    id: row.id, name: row.title ?? (row.chat ? "New chat" : "New session"), used: Date.parse(row.updated_at) || 0,
    root: rootOf(row), state: "idle", branch: row.branch ?? null, pull: known.pullOf?.(row) ?? null,
    from: row.source === "automation" ? "automation" : !known.own || known.own.has(row.id) ? "app" : "terminal",
    isPinned: row.pinned === true, isArchived: row.archived === true,
  };
  const now = row.running;
  if (now) {
    item.since = Date.parse(now.since) || item.used;
    item.used = Math.max(item.used, item.since);
  }
  if (now?.state === "needs_you") {
    item.mark = item.state = "needsYou";
    item.line = now.line ?? now.event?.line;
  } else if (now?.state === "working") {
    item.mark = item.state = "working";
  } else {
    // It is news until the owner has looked.
    const event = now ? now.event : row.ended;
    const isNews = event && !known.inView.has(row.id) && Date.parse(event.at) > (known.seen.get(row.id) ?? -Infinity);
    if (isNews && now && event.kind === "needs_you" && PAUSES.includes(event.line)) {
      item.mark = "paused";
      item.state = "finished";
      item.line = event.line;
    }
    if (isNews && (event.kind === "finished" || event.kind === "error")) {
      item.mark = event.kind === "error" ? "failed" : "finished";
      item.state = "finished";
      item.line = event.line;
    }
  }
  return item;
}

/** `next` in the order that `shown` has, with what is new at the end of its place. */
export function heldAs(next: Lists, shown: Lists): Lists {
  const ordered = <T>(all: T[], old: T[], key: (it: T) => string) => {
    const byKey = new Map(all.map((it) => [key(it), it]));
    const known = new Set(old.map(key));
    return [
      ...old.flatMap((it) => byKey.get(key(it)) ?? []), ...all.filter((it) => !known.has(key(it))),
    ];
  };
  const before = new Map(shown.groups.map((it) => [it.root, it.items]));
  const parts = new Map(shown.sections.map((it) => [it.id, it.items]));
  return {
    waiting: ordered(next.waiting, shown.waiting, (it) => it.id),
    pinned: ordered(next.pinned, shown.pinned, (it) => it.id),
    chats: { ...next.chats, items: ordered(next.chats.items, shown.chats.items, (it) => it.id) },
    sections: next.sections.map((it) => ({ ...it, items: ordered(it.items, parts.get(it.id) ?? [], (one) => one.id) })),
    groups: ordered(next.groups, shown.groups, (it) => it.root).map((group) => ({
      ...group, items: ordered(group.items, before.get(group.root) ?? [], (it) => it.id),
    })),
  };
}

/**
 * What the owner set up in the app: the workspaces that they opened here, and the sessions that were
 * started or continued here.
 */
export interface Own {
  roots: string[];
  sessions: string[];
  /** The projects whose sessions are folded away, and `PROJECTS` when all projects are. */
  closed: string[];
  /** How the sidebar is grouped, ordered, and filtered. */
  view?: Partial<View>;
  /** The pages that have a row at the bottom of the sidebar. The others are in the menu there. */
  foot?: FootPage[];
  /** The folder that the last new project went into. */
  projects?: string;
  /** Whether the owner began a chat, so that there is something to show without any project. */
  chats?: boolean;
}

export const ownLists = (own: Own, row: Servo.SessionRow, showsTerminal: boolean) =>
  (row.chat || own.roots.includes(rootOf(row))) &&
  (showsTerminal || own.sessions.includes(row.id) || row.source === "automation");

/** The workspaces, with what Servo knows of them. */
export const ownSpaces = (own: Pick<Own, "roots">, known: Servo.Workspace[]): Servo.Workspace[] =>
  own.roots.map((root) => known.find((it) => it.root === root) ?? { name: nameOf(root), root });
