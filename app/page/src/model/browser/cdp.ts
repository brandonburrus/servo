/** A way to one tab of a Chromium, one message of its developer protocol at a time. */
export interface Wire {
  send(message: string): void;
  /** Hear what it says, until the answer is called. */
  hear(heard: (message: string) => void): () => void;
}

/** What the protocol answers and tells is untyped, and each place reads only what it needs. */
export type Told = any;

export class Refused extends Error {}

/** One side of the protocol: of a tab, or of a frame in it that has a process of its own. */
export interface Talk {
  send(method: string, params?: object): Promise<Told>;
  on(method: string, listener: (it: Told) => void): () => void;
}

/** The developer protocol of one tab. */
export class Cdp implements Talk {
  private last = 0;
  private waiting = new Map<number, { done: (it: Told) => void; failed: (error: Error) => void; frame: string }>();
  /** By the frame's session, which is empty for the tab's own, and the method. */
  private listeners = new Map<string, Set<(it: Told) => void>>();
  private readonly unhear: () => void;
  private isOver = false;

  constructor(private readonly wire: Wire) {
    this.unhear = wire.hear((message) => this.heard(message));
  }

  private heard(message: string) {
    const { id, result, error, method, params, sessionId = "" } = JSON.parse(message);
    if (id === undefined) {
      for (const listener of this.listeners.get(`${sessionId} ${method}`) ?? []) listener(params);
      return;
    }
    const it = this.waiting.get(id);
    this.waiting.delete(id);
    if (error) it?.failed(new Refused(error.message));
    else it?.done(result);
  }

  send(method: string, params: object = {}): Promise<Told> {
    return this.asks("", method, params);
  }

  private asks(frame: string, method: string, params: object): Promise<Told> {
    if (this.isOver) return Promise.reject(new Refused("The tab is closed"));
    const id = ++this.last;
    return new Promise((done, failed) => {
      this.waiting.set(id, { done, failed, frame });
      this.wire.send(JSON.stringify({ id, method, params, ...(frame && { sessionId: frame }) }));
    });
  }

  on(method: string, listener: (it: Told) => void): () => void {
    return this.hears("", method, listener);
  }

  private hears(frame: string, method: string, listener: (it: Told) => void): () => void {
    const key = `${frame} ${method}`;
    const all = this.listeners.get(key) ?? new Set();
    this.listeners.set(key, all.add(listener));
    return () => all.delete(listener);
  }

  /** Talk to the frame that was attached as `session`. */
  within(session: string): Talk {
    return {
      send: (method, params = {}) => this.asks(session, method, params),
      on: (method, listener) => this.hears(session, method, listener),
    };
  }

  /** The frame of `session` is gone, and answers nothing any more. */
  leaves(session: string) {
    for (const key of this.listeners.keys()) if (key.startsWith(`${session} `)) this.listeners.delete(key);
    this.fails((it) => it.frame === session, "The frame is gone");
  }

  private fails(which: (it: { frame: string }) => boolean, why: string) {
    for (const [id, it] of this.waiting) {
      if (!which(it)) continue;
      this.waiting.delete(id);
      it.failed(new Refused(why));
    }
  }

  /** The tab is gone, so nothing answers any more. */
  end() {
    if (this.isOver) return;
    this.isOver = true;
    this.unhear();
    this.fails(() => true, "The tab is closed");
  }
}
