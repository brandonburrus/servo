import type * as Servo from "servo-protocol";

/** What the sidebar shows: the sessions that wait for the owner, and the others by workspace. */

export type Mark = "needsYou" | "working" | "finished" | "failed";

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
}

export interface Lists {
  waiting: Item[];
  groups: Group[];
}

/** How many sessions of a workspace are shown before the owner asks for the rest. */
const SHOWN = 10;

export const nameOf = (root: string) => root.split("/").findLast(Boolean) ?? root;
export const rootOf = (row: Servo.SessionRow) => row.root ?? row.cwd;

const descending = (a: Item, b: Item) => b.used - a.used || (a.id < b.id ? 1 : -1);

export function listsOf(
  rows: Iterable<Servo.SessionRow>,
  workspaces: Servo.Workspace[],
  now: {
    seen: Map<string, number>;
    inView: Set<string>;
    whole: Set<string>;
    /** The sessions that waited when the pointer came. No other row goes there or leaves. */
    held?: Set<string> | undefined;
  },
): Lists {
  const byRoot = new Map<string, Servo.SessionRow[]>();
  for (const it of workspaces) byRoot.set(it.root, []);
  for (const row of rows) {
    // An agent's session is part of the one that started it.
    if (row.parent_id != null || row.depth || row.archived) continue;
    const all = byRoot.get(rootOf(row));
    if (all) all.push(row);
    else byRoot.set(rootOf(row), [row]);
  }
  const waits = (it: Item) => now.held?.has(it.id) ?? it.mark === "needsYou";
  const waiting: Item[] = [];
  const groups = [...byRoot].map(([root, own]) => {
    const all = own.map((row) => itemOf(row, now.seen, now.inView)).sort(descending);
    const items = all.filter((it) => !waits(it));
    waiting.push(...all.filter(waits));
    const shown = now.whole.has(root) ? items : firstOf(items);
    const known = workspaces.find((it) => it.root === root);
    const group: Group = {
      root, name: known?.name ?? nameOf(root), icon: known?.icon ?? null,
      color: known?.color ?? null, isMissing: known?.missing ?? false, items: shown,
      more: items.length - shown.length, waiting: all.length - items.length,
    };
    return { group, used: all[0]?.used ?? -Infinity };
  });
  waiting.sort((a, b) => (a.since ?? a.used) - (b.since ?? b.used) || (a.id < b.id ? -1 : 1));
  groups.sort((a, b) => (a.used === b.used ? (a.group.root < b.group.root ? -1 : 1) : b.used - a.used));
  return { waiting, groups: groups.map((it) => it.group) };
}

/** The latest ones, with those that work or need the owner always among them. */
function firstOf(items: Item[]): Item[] {
  if (items.length <= SHOWN) return items;
  const isBusy = (it: Item) => it.mark === "needsYou" || it.mark === "working";
  let room = Math.max(SHOWN - items.filter(isBusy).length, 0);
  return items.filter((it) => isBusy(it) || room-- > 0);
}

function itemOf(row: Servo.SessionRow, seen: Map<string, number>, inView: Set<string>): Item {
  const item: Item = {
    id: row.id, name: row.title ?? "New session", used: Date.parse(row.updated_at) || 0,
    root: rootOf(row),
  };
  const now = row.running;
  if (!now) return item;
  item.since = Date.parse(now.since) || item.used;
  item.used = Math.max(item.used, item.since);
  if (now.state === "needs_you") {
    item.mark = "needsYou";
    item.line = now.line ?? now.event?.line;
  } else if (now.state === "working") {
    item.mark = "working";
  } else if (now.event && !inView.has(row.id)) {
    // It is news until the owner has looked.
    if (Date.parse(now.event.at) > (seen.get(row.id) ?? -Infinity)) {
      if (now.event.kind === "finished") item.mark = "finished";
      else if (now.event.kind === "error") item.mark = "failed";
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
  return {
    waiting: ordered(next.waiting, shown.waiting, (it) => it.id),
    groups: ordered(next.groups, shown.groups, (it) => it.root).map((group) => ({
      ...group, items: ordered(group.items, before.get(group.root) ?? [], (it) => it.id),
    })),
  };
}
