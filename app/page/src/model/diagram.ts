import type { Drawing } from "./drawing";
import { spelled } from "./seen";

/** How long one diagram may take. After that its text is shown, and the next ones get a new worker. */
const PATIENCE = 8000;
const KEPT = 200;

interface Job {
  id: number;
  text: string;
  isLight: boolean;
  done: (it: Drawing | null) => void;
}

/** Draws diagrams one after another, in a worker so that the page never waits, and keeps those drawn last. */
export class Diagrams {
  private kept = new Map<string, Drawing | null>();
  private asked = new Map<string, Promise<Drawing | null>>();
  private todo: Job[] = [];
  private now: Job | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private worker: Worker | null = null;
  private last = 0;

  constructor(private readonly make: () => Worker) {}

  /** The picture when it is drawn already, `null` when there is none, and `undefined` before that is known. */
  drawn(text: string, isLight: boolean): Drawing | null | undefined {
    return this.kept.get(`${isLight} ${text}`);
  }

  draw(text: string, isLight: boolean): Promise<Drawing | null> {
    const key = `${isLight} ${text}`;
    const known = this.kept.get(key);
    if (known !== undefined) return Promise.resolve(known);
    const asked = this.asked.get(key);
    if (asked) return asked;
    // What can't be seen is spelled out in the text, so that text is what is shown.
    const isPlain = spelled(text.replace(/\t/g, " ")) === text.replace(/\t/g, " ");
    const one = new Promise<Drawing | null>((done) => {
      if (!isPlain) return done(null);
      this.todo.push({ id: (this.last += 1), text, isLight, done });
      this.next();
    }).then((it) => {
      this.asked.delete(key);
      this.kept.set(key, it);
      if (this.kept.size > KEPT) this.kept.delete(this.kept.keys().next().value!);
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
      worker.onmessage = ({ data }: MessageEvent<{ id: number; drawing: Drawing | null }>) => {
        if (data.id === this.now?.id) this.end(data.drawing);
      };
      worker.onerror = () => worker === this.worker && this.fail();
    }
    const { id, text, isLight } = job;
    this.worker.postMessage({ id, text, isLight });
  }
  private fail() {
    this.worker?.terminate();
    this.worker = null;
    this.end(null);
  }
  private end(it: Drawing | null) {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    const job = this.now;
    this.now = null;
    job?.done(it);
    this.next();
  }
}

export const diagrams = new Diagrams(() => new Worker(new URL("./diagram-worker.ts", import.meta.url), { type: "module", name: "diagrams" }));

/** Whether the fence that ends `source` is closed. */
export const isClosed = (source: string) => /\n[ \t>]*(?:`{3,}|~{3,})[ \t]*\n*$/.test(source);
