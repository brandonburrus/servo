/** A way to one tab of a Chromium, one message of its developer protocol at a time. */
export interface Wire {
  send(message: string): void;
  /** Hear what it says, until the answer is called. */
  hear(heard: (message: string) => void): () => void;
}

/** What the protocol answers and tells is untyped, and each place reads only what it needs. */
export type Told = any;

export class Refused extends Error {}

/** The developer protocol of one tab. */
export class Cdp {
  private last = 0;
  private waiting = new Map<number, { done: (it: Told) => void; failed: (error: Error) => void }>();
  private listeners = new Map<string, Set<(it: Told) => void>>();
  private readonly unhear: () => void;
  private isOver = false;

  constructor(private readonly wire: Wire) {
    this.unhear = wire.hear((message) => this.heard(message));
  }

  private heard(message: string) {
    const { id, result, error, method, params } = JSON.parse(message);
    if (id === undefined) {
      for (const listener of this.listeners.get(method) ?? []) listener(params);
      return;
    }
    const it = this.waiting.get(id);
    this.waiting.delete(id);
    if (error) it?.failed(new Refused(error.message));
    else it?.done(result);
  }

  send(method: string, params: object = {}): Promise<Told> {
    if (this.isOver) return Promise.reject(new Refused("The tab is closed"));
    const id = ++this.last;
    return new Promise((done, failed) => {
      this.waiting.set(id, { done, failed });
      this.wire.send(JSON.stringify({ id, method, params }));
    });
  }

  on(method: string, listener: (it: Told) => void): () => void {
    const all = this.listeners.get(method) ?? new Set();
    this.listeners.set(method, all.add(listener));
    return () => all.delete(listener);
  }

  /** The tab is gone, so nothing answers any more. */
  end() {
    if (this.isOver) return;
    this.isOver = true;
    this.unhear();
    for (const { failed } of this.waiting.values()) failed(new Refused("The tab is closed"));
    this.waiting.clear();
  }
}
