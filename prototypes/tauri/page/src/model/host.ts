/**
 * What the page needs from whatever it runs in. The Tauri shell is one, and a page in a browser that
 * reaches `servo rpc` over a socket could be another.
 */
export interface Host {
  /** Start a `servo rpc`. `heard` gets its lines, and `over` what it wrote to its standard error. */
  start(heard: (lines: string[]) => void, over: (said: string) => void): Promise<void>;
  send(line: string): void;
  /** Close what it reads, so that it ends by itself. */
  close(): Promise<void>;
  /** End the process, as when it does not answer. */
  kill(): void;
  read(file: StoreFile): Promise<string | null>;
  write(file: StoreFile, text: string): Promise<void>;
  chooseFolder(): Promise<string | null>;
  openLink(url: string): void;
  reveal(path: string): void;
  /** Hear what the owner picks in the menus of the app, by the names in `App.tsx`. */
  picks(heard: (name: string) => void): void;
  /** The page is ready to leave. */
  quit(): void;
  /** A browser that lies under the page. Only an app for the desktop has one. */
  browser?: BrowserHost;
}

export interface BrowserHost {
  open(address: string, seen: (page: Seen) => void): Promise<void>;
  place(place: Opening): void;
  step(step: "back" | "forward" | "reload" | "stop"): void;
}

export interface Seen {
  address: string;
  title: string;
  isLoading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  problem: string | null;
}

/** Where the page leaves room for the browser. */
export interface Opening {
  x: number;
  y: number;
  width: number;
  height: number;
  radius: number;
  isShown: boolean;
  /** Something of the page is open that takes every click. */
  isCovered: boolean;
}

export type StoreFile = "drafts" | "workspaces";
