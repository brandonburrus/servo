import type { Drawing } from "./drawing";
import { spelled } from "./seen";

/** How long one diagram may take. After that its text is shown, and the next ones get a new worker. */
const PATIENCE = 8000;
const KEPT = 200;

interface Job {
  id: number;
  text: string;
  isLight: boolean;
  width: number | null;
  done: (it: Drawing | null) => void;
}

const keyOf = (text: string, isLight: boolean, width: number | null) => `${width ?? isLight} ${text}`;

/** Draws diagrams one after another, in a worker so that the page never waits, and keeps those drawn last. */
export class Diagrams {
  private kept = new Map<string, Drawing | null>();
  private asked = new Map<string, Promise<Drawing | null>>();
  private todo: Job[] = [];
  private now: Job | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private worker: Worker | null = null;
  private last = 0;
  /** Why those that are not drawn are not, in the words of mermaid. */
  private problems = new Map<string, string>();

  constructor(private readonly make: () => Worker) {}

  /** The picture when it is drawn already, `null` when there is none, and `undefined` before that is known. */
  drawn(text: string, isLight: boolean): Drawing | null | undefined {
    return this.kept.get(keyOf(text, isLight, null));
  }

  /** Why there is no picture of a diagram that was asked for. */
  problemOf(text: string, isLight: boolean, width: number | null = null): string | null {
    return this.problems.get(keyOf(text, isLight, width)) ?? null;
  }

  /** `width` is that of the place on a canvas, which has a look of its own in light and dark. */
  draw(text: string, isLight: boolean, width: number | null = null): Promise<Drawing | null> {
    const key = keyOf(text, isLight, width);
    const known = this.kept.get(key);
    if (known !== undefined) return Promise.resolve(known);
    const asked = this.asked.get(key);
    if (asked) return asked;
    // What can't be seen is spelled out in the text, so that text is what is shown.
    const isPlain = spelled(text.replace(/\t/g, " ")) === text.replace(/\t/g, " ");
    const one = new Promise<Drawing | null>((done) => {
      if (!isPlain) return done(null);
      this.todo.push({ id: (this.last += 1), text, isLight, width, done });
      this.next();
    }).then((it) => {
      this.asked.delete(key);
      this.kept.set(key, it);
      if (this.kept.size > KEPT) {
        const oldest = this.kept.keys().next().value!;
        this.kept.delete(oldest);
        this.problems.delete(oldest);
      }
      return it;
    });
    this.asked.set(key, one);
    return one;
  }

  private next() {
    const job = this.now ? undefined : this.todo.shift();
    if (!job) return;
    this.now = job;
    this.timer = setTimeout(() => this.fail(), PATIENCE);
    if (!this.worker) {
      const worker = (this.worker = this.make());
      worker.onmessage = ({ data }: MessageEvent<{ id: number; drawing: Drawing | null; problem?: string | null }>) => {
        if (data.id !== this.now?.id) return;
        this.end(data.drawing, data.problem);
      };
      worker.onerror = () => worker === this.worker && this.fail();
    }
    const { id, text, isLight, width } = job;
    this.worker.postMessage({ id, text, isLight, width });
  }
  private fail() {
    this.worker?.terminate();
    this.worker = null;
    this.end(null, "It took too long.");
  }
  private end(it: Drawing | null, problem?: string | null) {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    const job = this.now;
    this.now = null;
    if (job && problem) this.problems.set(keyOf(job.text, job.isLight, job.width), problem);
    job?.done(it);
    this.next();
  }
}

/** Graphviz and PlantUML have programs of their own, each in a worker that only begins with the first of its diagrams. */
const graphs = (name: "dot" | "plantuml") => new Diagrams(() => new Worker(new URL("./graph-worker.ts", import.meta.url), { type: "module", name }));
const make = () => new Worker(new URL("./diagram-worker.ts", import.meta.url), { type: "module", name: "diagrams" });
export const diagrams = new Diagrams(make);
/** Those of canvases have a worker of their own, since a page can ask for as many as it likes. */
export const canvasDiagrams = new Diagrams(make);

const BY_LANGUAGE: Record<string, Diagrams> = {};
for (const [by, names] of [[diagrams, "mermaid mmd"], [graphs("dot"), "dot graphviz gv"], [graphs("plantuml"), "plantuml puml uml"]] as const) for (const name of names.split(" ")) BY_LANGUAGE[name] = by;
/** What draws the diagrams of a language. */
export const drawerOf = (language: string | null): Diagrams | null => {
  const name = language?.toLowerCase() ?? "";
  return Object.hasOwn(BY_LANGUAGE, name) ? BY_LANGUAGE[name]! : null;
};

/** Whether the fence that ends `source` is closed. */
export const isClosed = (source: string) => /\n[ \t>]*(?:`{3,}|~{3,})[ \t]*\n*$/.test(source);
