import type * as Servo from "servo-protocol";
import ui from "../design/ui.json";
import type { Mark } from "./browser/marks";
import { tagOf } from "./names";
import { type Asked, type Drawing, type Offer, type Offers, type Source, fitting } from "./offers";
import { capital } from "./words";

/** The files and agents that a name can be of. */
export interface Named {
  /** From the project on, the best first. Folders end in a slash. */
  files: string[];
  agents: { name: string; note: string }[];
  /** More of them can be there in a moment. */
  isReading: boolean;
}

/** The files and agents of what Servo offers after an `@`. A file has a path and nothing else, and what has more, such as a resource of an MCP server, is for the model alone. */
export function namedOf({ rows = [], reading }: Servo.Completions): Named {
  return {
    files: rows.filter((it) => !it.kind && !it.label && !it.detail).map((it) => it.value),
    agents: rows.filter((it) => it.kind === "agent").map((it) => ({ name: it.value, note: it.detail ?? "" })),
    isReading: !!reading,
  };
}

const FILES_MOST = 7;
const PAGE_MOST = 4;
/** How long it waits before it asks again what is still being read. */
const WAITS = [40, 80, 160, 320, 640, 1000, 1000, 2000, 2000, 4000, 4000];

/** The word after `sign` that the caret is in, but not in a line for the shell. */
export function wordAt(text: string, at: number, word: RegExp): Asked | null {
  if (at < 0 || text.startsWith("!")) return null;
  const found = word.exec(text.slice(0, at));
  if (!found) return null;
  const rest = /^[^\s"]*"?/.exec(text.slice(at))![0];
  return { from: found.index, to: at + rest.length, typed: found[1] ?? found[2] ?? "" };
}

/** Ask, show what there is, and ask again while there can be more. `tell` answers whether that goes on. */
async function follow<T extends { isReading: boolean }>(ask: () => Promise<T>, isMine: () => boolean, show: (found: T, isLate: boolean) => void) {
  for (let n = 0; isMine(); n += 1) {
    const found = await ask();
    if (!isMine()) return;
    show(found, n > 3);
    const wait = WAITS[n];
    if (!found.isReading || wait === undefined) return;
    await new Promise((done) => setTimeout(done, wait));
  }
}

/** The list after an `@`. */
export function filesSource(named: (typed: string) => Promise<Named>, src: (path: string) => string): Source {
  let last = 0;
  const icon = (of: "folder" | "bot"): Drawing => ({ path: ui[of] });
  return {
    label: "Files and agents",
    nameWidth: 148,
    asks: (text, at) => wordAt(text, at, /(?<!\S)@(?:"([^"\n]*)|([^\s"]*))$/),
    find({ typed }, tell) {
      const mine = (last += 1);
      const show = (found: Named, isLate: boolean) => {
        const files = found.files.slice(0, FILES_MOST).map((path): Offer => {
          const isFolder = path.endsWith("/");
          const cut = path.replace(/\/$/, "").lastIndexOf("/") + 1;
          // A folder is gone into, so its name stays open.
          const open = tagOf(path);
          return {
            id: `file:${path}`, name: path.slice(cut), note: path.slice(0, Math.max(cut - 1, 0)), group: "Files",
            drawing: isFolder ? icon("folder") : { src: src(path) },
            put: isFolder ? open.replace(/"$/, "") : `${open} `,
          };
        });
        const agents = found.agents.map((it): Offer => ({
          id: `agent:${it.name}`, name: it.name, note: it.note, group: "Agents", drawing: icon("bot"), put: `@${it.name} `,
        }));
        const rows = [...files, ...agents];
        if (!rows.length && found.isReading && !isLate) return;
        tell({ rows, none: found.isReading ? "Looking through the files" : "No file or agent is called that", ...(found.isReading ? { isComing: true } : {}) });
      };
      follow(() => named(typed), () => mine === last, show)
        .catch(() => mine === last && tell({ rows: [], none: "", isAbsent: true }));
    },
  };
}

const ISSUE = "M1.330 8a6.670 6.670 0 1 0 13.330 0a6.670 6.670 0 1 0 -13.330 0M7.330 8a.670 .670 0 1 0 1.330 0a.670 .670 0 1 0 -1.330 0";
const PULLS: Record<string, [path: string, color: string]> = {
  open: [ui["git-pull-request"], "var(--ok)"], draft: [ui["git-pull-request-draft"], "var(--dim)"],
  merged: [ui["git-merge"], "var(--c3)"], closed: [ui["git-pull-request-closed"], "var(--bad)"],
};
const ISSUES: Record<string, string> = { open: "var(--ok)", completed: "var(--c3)" };

/** The icon of a pull request or an issue, by how it stands. */
export function drawingOf(isPull: boolean, state?: string | null, isUnknown = false): { path: string; color: string } {
  const [path, color] = isPull ? (PULLS[state ?? ""] ?? PULLS.open!) : [ISSUE, ISSUES[state ?? ""] ?? "var(--dim)"];
  return { path, color: isUnknown ? "var(--dim)" : color };
}

/** The list after a `#`. Servo finds numbers, and the words of a title are looked for here. */
export function numbersSource(numbers: () => Promise<Servo.Completions>, onPage: (typed: string) => Promise<Mark[]> = async () => []): Source {
  let last = 0;
  return {
    label: "Things on the page, pull requests, and issues",
    nameWidth: 148,
    asks: (text, at) => wordAt(text, at, /(?<!\S)#([^\s#"]*)$/),
    find({ typed }, tell) {
      const mine = (last += 1);
      const page = onPage(typed).catch(() => []).then((marks) => marks.slice(0, PAGE_MOST).map((it): Offer => ({
        id: `mark:${it.tag}`, name: it.name, note: it.what, drawing: { path: ui["square-dashed-mouse-pointer"], color: "var(--accent)" }, group: "On this page",
        tags: [{ text: `#${it.tag}` }], put: `#${it.tag} `,
      })));
      let here: Offer[] = [];
      let there: Offers = { rows: [], none: "Asking GitHub", isComing: true };
      const tells = () => {
        if (mine !== last) return;
        tell({ ...there, rows: [...here, ...there.rows], isAbsent: !!there.isAbsent && !here.length });
      };
      void page.then((rows) => {
        here = rows;
        if (rows.length) tells();
      });
      const show = (found: Servo.Completions, isLate: boolean) => {
        const all = (found.rows ?? []).map((it) => {
          const isPull = !!it.detail?.endsWith("PR");
          const title = (it.label ?? "").replace(/^#\d+: /, "");
          return { number: it.value, isPull, title: title || capital(it.detail ?? ""), drawing: drawingOf(isPull, it.state) };
        });
        const fits = /^\d+$/.test(typed)
          ? all.filter((it) => it.number.startsWith(typed) || it.title.includes(typed))
          : fitting(all, typed, (it) => it.title);
        const rows = [...fits.filter((it) => it.isPull), ...fits.filter((it) => !it.isPull)].map((it): Offer => ({
          id: it.number, name: it.title, drawing: it.drawing, group: it.isPull ? "Pull requests" : "Issues",
          tags: [{ text: `#${it.number}` }], put: `#${it.number} `,
        }));
        if (!rows.length && found.reading && !isLate) return;
        const offers: Offers = {
          rows, none: found.problem ?? (found.reading ? "Asking GitHub" : "No issue or pull request like that"), ...(found.reading && !found.problem ? { isComing: true } : {}),
        };
        there = { ...offers, isAbsent: !!found.absent };
        tells();
      };
      follow(async () => {
        const found = await numbers();
        return { ...found, isReading: !!found.reading };
      }, () => mine === last, show)
        .catch(() => {
          there = { rows: [], none: "", isAbsent: true };
          tells();
        });
    },
  };
}
