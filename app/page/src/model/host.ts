import type { CallKind } from "./calls";
import type { Given } from "./attach";
import type { Chromium } from "./browser/views";
import type { BrowsersHost } from "./browsers";
import type { Look, LookChange } from "./look";
import type { PanelHost } from "./quick";
import type { Shells } from "./terminals";

/**
 * What the page needs from whatever it runs in. The Tauri shell is one, and a page in a browser that
 * reaches `servo rpc` over a socket could be another.
 */
export interface Host {
  /** Set in a browser: nothing can open on the computer that Servo runs on, and there is no window of its own. */
  readonly isAway?: boolean;
  /** The address of `public/frame.html`, which comes with a policy of its own and holds one canvas. */
  readonly frame?: string;
  /** Let a frame go to `address`, which is on this computer, where it can go nowhere else. */
  reaches?(address: string): Promise<void>;
  /**
   * The address of `public/live.html` for a page at `port` of this computer. It is not there where the page is open on
   * another computer than Servo runs on, which has no way to its servers.
   */
  live?(port: number): string;
  /** The address of `public/view.html`, whose policy lets the view of an MCP server reach these sites alone. */
  view?(sites: { connect: string[]; resources: string[] }): string;
  /** Let the views go to these sites, where something outside of the page has to know. */
  reachesSites?(sites: string[]): Promise<void>;
  /** The browsers that are signed in, where this is one of them. */
  readonly browsers?: BrowsersHost;
  /** Whether `start` itself waits and tries until it gets through, so that no loss is the last one. */
  readonly triesAgain?: boolean;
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
  /** The folders that the app was asked to open since the last call, as `servo app` does. `picks` hears `opened` for a new one. */
  opened?(): Promise<string[]>;
  /** Where to write a file that is called `name` at first, as the owner chooses. Nothing is at that place then. */
  chooseSave(name: string): Promise<string | null>;
  /** The file is at the place that `chooseSave` gave, so it can replace an old one. It says where it is now. */
  saved(out: string): Promise<string>;
  chooseFiles(): Promise<Given[]>;
  /** The paths of the files that the owner copied, such as in the Finder. */
  copiedFiles(): Promise<string[]>;
  /** Hear of files that are dropped on the window, until the answer is called. */
  drops(heard: (files: Given[]) => void, over: (isOver: boolean) => void): () => void;
  /** The owner drags the file at `path` out of the window, so the shell goes on with that. A browser can't. */
  drag?(path: string): void;
  openLink(url: string): void;
  /** Close the window that the page is in. A browser does that itself. */
  closeWindow?(): void;
  reveal(path: string): void;
  /** Open a file in the app that the owner uses for text. It never runs it. */
  edit(path: string): void;
  /** Hear what the owner picks in the menus of the app, by the names in `App.tsx`. */
  picks(heard: (name: string) => void): void;
  /** How the app looks now, and from then on whenever that changes. */
  look(heard: (look: Look) => void): Promise<Look>;
  /** Hear when the window begins and ends to fill the screen, where macOS hides its buttons. */
  fills(heard: (isFull: boolean) => void): void;
  /** Keep a change of it, where `null` takes a value back to what it is by itself. */
  prefer(change: LookChange): Promise<void>;
  /** The font families there are, for text and for code. */
  fonts(): Promise<{ text: string[]; code: string[] }>;
  /** Open the settings, on `page` if there is one. */
  openSettings(page?: string): void;
  /**
   * Hear when the window of the settings is opened, on a page if one was asked for, and `null` when it is closed. It is
   * made before anybody asks for it, and stays when it is closed. Without this, a window is there only while it is seen.
   */
  opens?(heard: (page: string | null) => void): void;
  /** Whether macOS lets the app show notices. `null` when the app can't show any. */
  notifying(): Promise<Standing | null>;
  /** Have macOS ask the owner for that. It does so once, and later only its settings change it. */
  allowNotices(): Promise<Standing | null>;
  /** Open the place where macOS keeps that. */
  noticeSettings(): void;
  /** Open the place where macOS keeps which apps may use the microphone. */
  microphoneSettings?(): void;
  /** Set where a notice shows the name of its session and never a question or a command, and can only refuse or open. */
  readonly tellsLittle?: boolean;
  /** Show a notice, outside of the window. */
  notify(notice: Notice): void;
  withdraw(id: string): void;
  /** Hear what the owner does with one. `act` is null for a click on the notice itself. */
  acted(heard: (id: string, act: string | null, text?: string) => void): void;
  /** Hear whether the window is in front, now and whenever that changes. */
  fronts(heard: (isFront: boolean) => void): void;
  /** The page has something to show, so its window appears. */
  drawn(isPainted: boolean): void;
  /** Bring the window to the front. */
  show(): void;
  /** Servo's settings are not what they were, so what shows sessions reads them again. */
  settingsChanged(): void;
  /** Leave the settings, and put `text` in the message field. `picks` of the main window hears `write` and the text. */
  writeMessage(text: string): void;
  /** The Chromium of the app, where it has one. */
  readonly chromium?: Chromium;
  /** The menu bar and the panel over other apps, where there are some. */
  readonly panel?: PanelHost;
  /** The shells of the owner, where the app runs on their computer. */
  readonly shells?: Shells;
  /** The other apps of this computer, where the shell can open a folder in them. */
  readonly apps?: OwnApps;
  /** The window's own buttons, where the page has to draw them. */
  readonly window?: OwnWindow;
  /** Newer versions of the app, where it can install one by itself. */
  readonly updates?: OwnUpdates;
  /** The page is ready to leave. `again` starts the app once more, which only one with `updates` can. */
  quit(again?: boolean): void;
}

export type Press = "minimize" | "maximize" | "close";
export interface OwnUpdates {
  /** The newer version, if there is one. */
  found(): Promise<string | null>;
  /** Have it installed. It says whether the owner went on with it, and fails with a sentence. */
  install(): Promise<boolean>;
}

/** An app that can open a folder. */
export interface OwnApp {
  /** Where it is, which no other app has. */
  path: string;
  name: string;
  /** The address of its icon, if it has one. */
  icon: string | null;
}
export interface OwnApps {
  /** The ones that people write and run code in, as far as they are installed, and those at `added`. */
  list(added: string[]): Promise<OwnApp[]>;
  /** Open `folder` in the app at `path`, or in the `Finder`. It fails with a sentence. */
  open(path: string, folder: string): Promise<void>;
  /** Have the owner choose one, which can be none. */
  choose(): Promise<OwnApp | null>;
}

export interface OwnWindow {
  /** What stands at each end of the window, from left to right, as the desktop has it. */
  readonly left: Press[];
  readonly right: Press[];
  press(press: Press): void;
  /** Hear when the window begins and ends to fill the desktop. */
  grows(heard: (isLarge: boolean) => void): void;
}

/** The settings can only be closed. */
export const closes = <T extends Pick<OwnWindow, "left" | "right">>(it: T): T => ({
  ...it, left: it.left.filter((one) => one === "close"), right: it.right.filter((one) => one === "close"),
});

/** `off` when the owner said no, or turned it off later. */
export type Standing = "unasked" | "on" | "off";

export interface NoticeAct {
  id: string;
  name: string;
  /** What stands in the field that it opens, and on the button beside that. */
  hint?: string;
  send?: string;
}
export interface Notice {
  id: string;
  title: string;
  body: string;
  /** What the session calls the owner for. The shell has a picture for each of these. */
  kind?: Exclude<CallKind, "warning">;
  isLoud: boolean;
  acts: NoticeAct[];
}

export type StoreFile = "drafts" | "edits" | "tabs" | "workspaces" | "launch";
