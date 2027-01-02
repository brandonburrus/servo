import type * as Servo from "servo-protocol";
import ui from "../design/ui.json";
import type { Desk } from "./desk";
import { wordAt } from "./mentions";
import type { Name } from "./names";
import type { Offer, Source } from "./offers";
import { isAgent, rootOf } from "./sidebar";

/** A session that a message can name. */
export interface Nearby {
  /** What follows the `&`: its title in quotes, or the start of its ID where a title would not do. */
  value: string;
  title: string | null;
  /** The start of its ID. */
  short: string;
  /** As Servo says it: `working`, `needs the user`, `idle`, or `saved`. */
  state: string;
  /** The project that it is of, when it is another one. */
  project: string | null;
}

/** The longest title, and the fewest characters of an ID, that Servo shows. */
const TITLE = 60;
const SHOWN = 6;
const OTHERS_MOST = 5;

/** A title as Servo lists it, which is how a message names it. */
export function listed(title: string): string {
  const line = [...title.split(/\s+/).filter(Boolean).join(" ")];
  return line.length <= TITLE ? line.join("") : `${line.slice(0, TITLE - 1).join("")}…`;
}

/** What `rows` says of the sessions, whose details end in how they stand and the start of their ID. */
export function nearbyOf({ rows = [] }: Servo.Completions, isElsewhere = false): Nearby[] {
  return rows.filter((it) => it.kind !== "elsewhere").map((it) => {
    const [short = it.value, state = "", ...project] = (it.detail ?? "").split(" · ").reverse();
    return { value: it.value, title: it.label?.replace(/^"|"$/g, "") ?? null, short, state, project: isElsewhere ? project.reverse().join(" · ") || null : null };
  });
}

const stateOf = ({ running }: Servo.SessionRow) =>
  (!running ? "saved" : running.state === "needs_you" ? "needs the user" : running.state === "working" ? "working" : "idle");

/** The sessions that `own` can name: the owner's, without those that were put away and itself. */
const nameable = (desk: Desk, own: string | null) => desk.all.filter((it) => !isAgent(it) && !it.archived && it.id !== own);

/** What the app knows by itself of the sessions that fit `typed`, before there is a session that Servo could be asked in. */
export function nearbyIn(desk: Desk, root: string, own: string | null, typed: string): Nearby[] {
  const all = nameable(desk, own).sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  const low = typed.replace(/"/g, "").toLowerCase();
  const found = all.flatMap((it): Nearby[] => {
    const title = it.title ? listed(it.title) : null;
    if (!title?.toLowerCase().includes(low) && !it.id.toLowerCase().startsWith(low)) return [];
    let size = SHOWN;
    while (size < it.id.length && desk.all.some((one) => one !== it && one.id.startsWith(it.id.slice(0, size)))) size += 1;
    const short = it.id.slice(0, size);
    const isOwn = title && !title.includes('"') && all.filter((one) => one.title && listed(one.title) === title).length === 1;
    return [{ value: isOwn ? `"${title}"` : short, title, short, state: stateOf(it), project: rootOf(it) === root ? null : desk.nameOf(rootOf(it)) }];
  });
  return [...found.filter((it) => !it.project), ...found.filter((it) => it.project)];
}

/** The session that `name` stands for, first of those of the project at `root`. */
export function sessionNamed(desk: Desk, root: string, own: string | null, { path, isQuoted }: Pick<Name, "path" | "isQuoted">): Servo.SessionRow | null {
  const start = path.toUpperCase();
  const all = nameable(desk, own).filter((it) => (isQuoted ? !!it.title && listed(it.title) === path : it.id.toUpperCase().startsWith(start)));
  return all.find((it) => rootOf(it) === root) ?? all[0] ?? null;
}
/** How it stands and where, in words. */
export const aboutSession = (desk: Desk, root: string, row: Servo.SessionRow): string => {
  const state = { "needs the user": "Needs you", working: "Working", idle: "Open", saved: "Not open" }[stateOf(row)]!;
  return rootOf(row) === root ? state : `${desk.nameOf(rootOf(row))}, ${state.toLowerCase()}`;
};

const TAGS: Record<string, { text: string; color: string }> = {
  working: { text: "Working", color: "var(--accent)" }, "needs the user": { text: "Needs you", color: "var(--need)" },
};

/** The list after an `&`. `&&`, `R&D`, and `a & b` open nothing, and neither does a word that no session has. */
export function sessionsSource(find: (typed: string) => Promise<Nearby[] | null>): Source {
  let last = 0;
  return {
    label: "Sessions",
    nameWidth: 200,
    asks: (text, at) => wordAt(text, at, /(?<!\S)&(?:"([^"\n]*)|([^\s"&]*))$/),
    find({ typed }, tell) {
      const mine = (last += 1);
      find(typed).then((found) => {
        if (mine !== last) return;
        const all = found ?? [];
        const [here, others] = [all.filter((it) => !it.project), all.filter((it) => it.project).slice(0, OTHERS_MOST)];
        const rows = [...here, ...others].map((it): Offer => ({
          id: `session:${it.short}`, name: it.title ?? `Session ${it.short}`, ...(it.project ? { note: it.project } : {}),
          drawing: { path: ui["message-circle"], color: "var(--session)" }, put: `&${it.value} `,
          ...(others.length ? { group: it.project ? "Other projects" : "This project" } : {}),
          // Two that are called the same are told apart by their IDs.
          tags: [...(it.title && !it.value.startsWith('"') ? [{ text: it.short }] : []), ...(TAGS[it.state] ? [TAGS[it.state]!] : [])],
        }));
        tell({ rows, none: "No session is called that", isAbsent: !rows.length && !typed });
      }, () => mine === last && tell({ rows: [], none: "", isAbsent: true }));
    },
  };
}
