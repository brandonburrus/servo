import type { Conversation } from "./conversation";
import { Store } from "./store";
import type { Terminal } from "./terminals";

/** MOCK. Scripts of a project and the apps its folder can be opened in. */
export interface Script {
  id: string; name: string; command: string;
  /** What the file says it does, which says more than the command that starts it. */
  does: string;
  /** The file of the project that has it. One that was added here has none. */
  from: string | null;
  /** One that was added here is kept in the project's .servo.json, or only for the owner. */
  isShared?: boolean;
}
export interface Run { is: "starting" | "running" | "failed" | "done"; terminal: Terminal; address?: string; code?: number }

const of = (from: string, start: string, all: [name: string, does: string][]): Script[] => all.map(([name, does]) => ({ id: `${from} ${name}`, name, command: `${start}${name}`, does, from }));
export const FOUND: Script[] = [
  ...of("docs/package.json", "npm --prefix docs run ", [["dev", "astro dev"], ["build", "astro build"], ["check", "astro check"]]),
  ...of("Taskfile.yml", "task ", [["serve", "cargo run -- --port 5480"], ["test", "cargo test"], ["test:load", "k6 run load/keys.js"], ["lint", "cargo clippy --all-targets"], ["db:migrate", "sqlx migrate run"]]),
  { id: "gh setup", name: "Setup docs", command: "npm --prefix docs ci", does: "npm --prefix docs ci", from: ".github/github-app.yml" },
  { id: "gh run", name: "Run docs", command: "npm --prefix docs run dev", does: "npm --prefix docs run dev", from: ".github/github-app.yml" },
];
const KINDS: Script[] = ([
  ["package.json", "pnpm run ", "dev", "vite"], ["deno.json", "deno task ", "start", "deno run -A main.ts"], ["pyproject.toml", "poe ", "test", "pytest"], ["pixi.toml", "pixi run ", "train", "python train.py"],
  ["composer.json", "composer ", "serve", "php artisan serve"], [".cargo/config.toml", "cargo ", "xtask", "run --package xtask --"], ["Makefile.toml", "cargo make ", "ci", "cargo test --all"], ["Makefile", "make ", "build", "go build ./..."],
  ["justfile", "just ", "fmt", "dprint fmt"], ["Taskfile.yml", "task ", "lint", "cargo clippy"], ["mise.toml", "mise run ", "db", "docker compose up db"], ["Procfile.dev", "", "web", "bin/rails server"], [".vscode/tasks.json", "", "Watch", "tsc --watch"],
  [".zed/tasks.json", "", "Bench", "cargo bench"], [".github/github-app.yml", "", "Run docs", "npm --prefix docs run dev"], [".conductor/settings.toml", "", "app", "bin/dev"], [".codex/environments/environment.toml", "", "Run", "npm start"],
] as const).map(([from, start, name, does]) => ({ id: `${from} ${name}`, name, command: start ? `${start}${name}` : does, does, from }));
const CUSTOM: Script = { id: "db", name: "Reset my database", command: "dropdb api_dev; createdb api_dev", does: "dropdb api_dev; createdb api_dev", from: null, isShared: false };
const DEV = "docs/package.json dev", LOAD = "Taskfile.yml test:load";
const ADDRESS: Record<string, string> = { "npm --prefix docs run dev": "localhost:4321", "task serve": "localhost:5480" };
export const APPS: [id: string, name: string, kind: "editor" | "terminal"][] = [
  ["zed", "Zed", "editor"], ["xcode", "Xcode", "editor"], ["studio", "Android Studio", "editor"], ["ghostty", "Ghostty", "terminal"], ["terminal", "Terminal", "terminal"],
];

class Launch extends Store {
  scripts = [...FOUND, CUSTOM];
  pins = [DEV, LOAD];
  /** The one that ran last. */
  last: string | null = DEV;
  app: string | null = "zed";
  runs = new Map<string, Run>();
  /** The worktree that the session works in, or the project's own folder. */
  isTree = true;
  open: "run" | "more" | "apps" | null = null;
  /** The dialog for one that is added here. */
  dialog: Script | null = null;
  said: string | null = null;
  at: Conversation | null = null;
  private timer = 0;

  /** What the button runs: the last one, or before that the first that is pinned. */
  get chosen() {
    const of = (id: string | null | undefined) => this.scripts.find((it) => it.id === id);
    return of(this.last) ?? of(this.pins[0]) ?? null;
  }
  put(to: Partial<Pick<Launch, "scripts" | "pins" | "last" | "app" | "isTree" | "open" | "dialog" | "at">>) {
    Object.assign(this, to);
    this.changed();
  }
  pin(id: string) {
    this.put({ pins: this.pins.includes(id) ? this.pins.filter((it) => it !== id) : [...this.pins, id] });
  }
  runOf(it: Terminal) {
    return [...this.runs].find(([, run]) => run.terminal === it);
  }
  private sets(id: string, run: Partial<Run>) {
    const now = this.runs.get(id);
    if (!now) return;
    this.runs = new Map(this.runs).set(id, { ...now, ...run });
    this.changed();
  }
  start(script: Script) {
    const at = this.at!;
    const all = at.terminals!;
    this.open = null;
    this.last = script.id;
    (globalThis as { quietShell?: boolean }).quietShell = true;
    const had = this.runs.get(script.id)?.terminal;
    if (had && all.all.includes(had)) all.pick(had);
    else all.plus();
    const terminal = all.shown!;
    terminal.rename(script.name);
    at.showPanel(true, "Terminal");
    this.runs = new Map(this.runs).set(script.id, { is: "starting", terminal });
    this.changed();
    setTimeout(() => terminal.write(`${script.command}\r`), 500);
    const address = ADDRESS[script.command];
    setTimeout(() => {
      if (this.runs.get(script.id)?.is !== "starting") return;
      if (address) {
        this.sets(script.id, { is: "running", address });
        // Only a server that answers with a page has it shown.
        if (script.command.includes("docs")) setTimeout(() => this.runs.get(script.id)?.is === "running" && this.page(script.id, false), 900);
      } else this.sets(script.id, script.id === LOAD ? { is: "failed", code: 1 } : { is: "done" });
    }, 2200);
  }
  stop(id: string) {
    const run = this.runs.get(id);
    run?.terminal.write("\x03");
    this.runs = new Map(this.runs);
    this.runs.delete(id);
    this.changed();
  }
  page(id: string, closes = true) {
    const address = this.runs.get(id)?.address;
    if (!address || !this.at?.browser) return;
    if (closes) this.open = null;
    this.at.showPanel(true, "Browser");
    void this.at.browser.goes(`http://${address}/`);
    this.changed();
  }
  log(id: string) {
    const run = this.runs.get(id);
    if (!run) return;
    this.open = null;
    this.at!.terminals!.pick(run.terminal);
    this.at!.showPanel(true, "Terminal");
    this.changed();
  }
  opens(name: string, id?: string) {
    if (id) this.app = id;
    this.open = null;
    this.says(name === "Finder" ? `Shows ${this.folder} in Finder` : `Opens ${this.folder} in ${name}`);
  }
  says(text: string) {
    this.said = text;
    clearTimeout(this.timer);
    this.timer = window.setTimeout(() => { this.said = null; this.changed(); }, 2600);
    this.changed();
  }
  get folder() {
    return this.isTree ? "~/.servo/worktrees/api/webhooks" : "~/code/api";
  }
  keeps(script: Script) {
    this.scripts = this.scripts.some((it) => it.id === script.id) ? this.scripts.map((it) => (it.id === script.id ? script : it)) : [...this.scripts, script];
    this.dialog = null;
    this.changed();
  }
  drops(id: string) {
    this.scripts = this.scripts.filter((it) => it.id !== id);
    this.pins = this.pins.filter((it) => it !== id);
    this.dialog = null;
    this.changed();
  }
}
export const launch = new Launch();

/** The page around the mock shows its states. */
addEventListener("message", ({ data }) => {
  const at = launch.at;
  if (!at || typeof data?.mock !== "string") return;
  const full = () => { if (!launch.scripts.length || launch.scripts === KINDS) launch.scripts = [...FOUND, CUSTOM]; if (!launch.pins.length) { launch.pins = [DEV, LOAD]; launch.last ??= DEV; } };
  const starts = (id: string) => launch.start(FOUND.find((it) => it.id === id)!);
  launch.put({ open: null, dialog: null });
  const go: Record<string, () => void> = {
    run: () => { full(); launch.put({ open: "run" }); },
    first: () => launch.put({ scripts: FOUND, pins: [], last: null, open: "run" }),
    kinds: () => launch.put({ scripts: KINDS, pins: [], last: null, open: "run" }),
    none: () => launch.put({ scripts: [], pins: [], last: null, open: "run" }),
    docs: () => { full(); starts(DEV); },
    fails: () => { full(); starts(LOAD); },
    add: () => { full(); launch.put({ dialog: fresh() }); },
    more: () => launch.put({ open: "more" }), apps: () => launch.put({ open: "apps" }),
  };
  go[data.mock]?.();
});
export const fresh = (): Script => ({ id: `own ${Date.now()}`, name: "", command: "", does: "", from: null, isShared: false });
