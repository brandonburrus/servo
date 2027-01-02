import { type CallKind, callIn } from "./calls";
import { hint } from "./keys";
import type { PageId } from "./pages";
import type { Place } from "./place";
import { Problem } from "./server";
import { Search } from "./search";
import { CHATS, type Item, calls, itemOf } from "./sidebar";
import { Store } from "./store";
import { ago, hasWords } from "./words";

export type HitKind = "Sessions" | "In conversations" | "Files" | "Commands" | "Settings";
export interface Hit {
  /** What stays the same for it while more is found. */
  id: string;
  kind: HitKind;
  name: string;
  note: string;
  /** What stands at the right: a time, or the keys that do the same. */
  end: string;
  /** The workspace whose icon it has. */
  root?: string;
  /** What the session calls the owner for. */
  call?: CallKind;
  /** The icon of a command that has its own. */
  icon?: "folder";
  path?: string;
  /** It was found for what stood in the field before, and stays only until there is more. */
  isOld?: boolean;
  go: () => void;
}

const MOST = 5;
const MOST_AT_FIRST = 3;
const WAIT = 80;
const DOCS = "https://getservo.dev/docs/";
const SETTINGS: [PageId, string, string][] = [
  ["general", "General", "Starting, messages, commands"], ["look", "Appearance", "Theme, colors, fonts, text size"],
  ["keys", "Shortcuts", "The keys of every menu item"],
  ["browser", "Browser", "Sites, cookies, on and off"],
  ["models", "Models", "Defaults, backup"], ["providers", "Providers", "Keys, sign in"],
  ["permissions", "Permissions", "Rules, modes, reviewer"], ["budgets", "Budgets", "Limits on cost and turns"], ["github", "GitHub", "Sign in, repositories"],
  ["git", "Git", "Branches, worktrees, commits"], ["skills", "Skills", "Yours, and who may start each"], ["hooks", "Hooks", "Commands that run at set moments"],
  ["texts", "Instructions", "What every session is told"],
  ["widgets", "Widgets", "Yours, and where each stands"], ["agents", "Agents", "Yours, and how many at once"], ["plugins", "Plugins", "What is on"],
  ["mcp", "MCP servers", "Tools from other programs"], ["storage", "Storage", "Limits, largest sessions"],
];

/** What `⌘K` finds: sessions, what was said in them, files, commands, and settings. */
export class Palette extends Store {
  text = "";
  private paths: string[] = [];
  /** What `paths` were found for. */
  private pathsOf = "";
  private chosen: string | null = null;
  private asked = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  readonly search: Search;
  private readonly leave: () => void;

  constructor(private readonly place: Place, private readonly acts: Record<string, () => void>) {
    super();
    this.search = new Search(place.desk);
    this.leave = this.search.subscribe(() => this.changed());
  }
  close() {
    clearTimeout(this.timer);
    this.leave();
  }

  type(text: string) {
    this.text = text;
    this.chosen = null;
    this.search.for(text);
    this.look(text.trim());
    this.changed();
  }
  private look(text: string) {
    clearTimeout(this.timer);
    const mine = (this.asked += 1);
    const { root } = this.place;
    if (!text || !root || root === CHATS) {
      this.paths = [];
      return;
    }
    this.timer = setTimeout(() => {
      this.place.desk.server.call("files.find", { root, text }, (it) => {
        if (mine !== this.asked) return;
        this.pathsOf = text;
        this.paths = it instanceof Problem ? [] : it.paths.filter((path) => !path.endsWith("/"));
        this.changed();
      });
    }, WAIT);
  }

  get hits(): Hit[] {
    const { place } = this;
    const { desk } = place;
    const text = this.text.trim();
    const most = text ? MOST : MOST_AT_FIRST;
    const fits = (hit: Hit) => hasWords(`${hit.name} ${hit.note} ${hit.call ? hit.end : ""}`, text);
    const session = (it: Item): Hit => {
      const own = { id: it.id, kind: "Sessions", name: it.name, root: it.root, go: () => place.open(it.id) } as const;
      const call = callIn(desk, it);
      if (!call) return { ...own, note: desk.nameOf(it.root), end: ago(it.used) };
      desk.manage.about(it.id);
      return { ...own, call: call.kind, note: call.title, end: desk.nameOf(it.root) };
    };
    const all = desk.items();
    const first = desk.lists.waiting.filter(calls);
    const sessions = [...first, ...all.filter((it) => !first.some((one) => one.id === it.id))];
    const shown = new Set(all.map((it) => it.id));
    const said = !text ? [] : this.search.found.flatMap((found): Hit[] => {
      const line = found.matches.find((it) => it.kind !== "title");
      const { id } = found.session;
      if (!line || !shown.has(id)) return [];
      // What an agent said is not in the conversation itself.
      const at = line.session === id ? { seq: line.seq, text: this.search.text } : undefined;
      const item = itemOf(found.session, { seen: new Map(), inView: new Set() });
      return [{
        id: `said ${id}`, kind: "In conversations", name: item.name, note: line.text, root: item.root, end: ago(Date.parse(line.at)),
        isOld: this.search.text !== this.text.trim(), go: () => place.open(id, at),
      }];
    });
    const { root } = place;
    const files = this.paths.map((path): Hit => ({
      id: `file ${path}`, kind: "Files", name: path.split("/").at(-1)!, note: path.split("/").slice(0, -1).join("/"), end: "", path, isOld: this.pathsOf !== this.text.trim(),
      go: () => place.showsFile(root!, path),
    }));
    return [
      sessions.map(session).filter(fits), said, text ? files : [], this.commands.filter(fits),
      SETTINGS.filter(([page]) => (page !== "browser" || desk.views) && (page !== "keys" || !!desk.host.panel)).map(([page, name, note]): Hit => ({
        id: `page ${page}`, kind: "Settings", name, note, end: "", go: () => desk.host.openSettings(page),
      })).filter(fits),
    ].flatMap((it) => (text && it[0]?.kind === "Commands" ? it : it.slice(0, most)));
  }

  private get commands(): Hit[] {
    const { place, acts } = this;
    const { desk, conversation: at } = place;
    const does = (id: string, name: string, note: string, end: string, go = acts[id]!): Hit =>
      ({ id: `do ${id}`, kind: "Commands", name, note, end, go });
    const own = at?.session && !at.isBlank ? at : null;
    const item = own && desk.item(own.session!);
    const canGo = !!item && desk.manage.canGo(item);
    return [
      does("new", "New session", "", hint("new")),
      does("sessions", "All sessions", "Everything that runs or ran", hint("sessions")),
      does("project", "New project…", "Makes an empty folder", hint("project")),
      does("automations", "Automations", "What starts by itself", hint("automations"), () => place.toPage({ is: "automations" })),
      does("workflows", "Workflows", "Plans that several agents carry out", hint("workflows"), () => place.toPage({ is: "workflows" })),
      does("folder", "Open folder…", "Adds a project", hint("folder")),
      ...(own ? [
        ...(place.canMakeProject ? [{ ...does("make", "Make this chat a project", "Its own folder, with git", "", () => place.makesProject(true)), icon: "folder" } as const] : []),
        ...(own.isChat ? [] : [does("changes", "Show changes", "", hint("changes"))]),
        ...(own.terminals ? [does("terminal", "Show the terminal", "Your own shell, in this session’s folder", hint("terminal"))] : []),
        ...(own.launch.isThere ? [does("run-script", own.launch.verb, own.launch.chosen?.command ?? "From the project’s files", hint("run-script"))] : []),
        ...(own.launch.launcher.canOpen && !own.isChat ? [does("open-in", own.launch.launcher.last ? `Open in ${own.launch.launcher.last.name}` : "Open in another app…", "", hint("open-in"))] : []),
        ...(own.repository.isShown ? [does("pulls", "Show pull requests", "", hint("pulls"))] : []),
        ...(own.isChat ? [] : [does("undo-files", "Undo changes to files…", "Shows what would change first", "", () => own.openUndo())]),
        does("cost", "See what this session cost", "By agent, message or model", "", () => desk.runs(own, "cost", "")),
        does("side", "Ask a side question", "Not part of the conversation", "", () => own.slash.showSide()),
        does("compact", "Compact the conversation", "", "", () => desk.runs(own, "compact", "")),
        does("rename", "Rename this session", "", hint("rename")),
        does("export", "Export this session…", "Markdown or JSON", hint("export")),
        ...(canGo && !item.isArchived ? [does("archive", "Archive this session", "Hides it from the list", hint("archive"))] : []),
        ...(canGo ? [does("delete", "Delete this session…", "Asks before it does", hint("delete"))] : []),
        ...(own.isChat ? [] : [does("files", "Show files", "", hint("files"))]),
        ...(own.branches.now?.repository ? [does("branches", "Switch branch…", "", hint("branches"))] : []),
        does("inspector", "Inspect this session", "What its context holds", hint("inspector")),
        ...(own.isWorking ? [does("stop", "Stop", "Ends the turn that runs", hint("stop"))] : []),
        ...(own.asks.length || own.waitsLater.length ? [does("card", "Go to the question", "", hint("card"))] : []),
        does("find", "Find in the conversation", "", hint("find")),
        does("end", "Go to the end", "", hint("end")),
        ...(own.browser?.canMark ? [does("annotate", "Annotate the page", "", hint("annotate"))] : []),
      ] : []),
      ...(at ? [
        does("panel", "Show or hide the side panel", "", hint("panel")), does("model", "Choose the model…", "", hint("model")), does("effort", "Choose the effort…", "", hint("effort")),
      ] : []),
      does("sidebar", "Show or hide the sidebar", "", hint("sidebar")),
      does("next-session", "Next session", "The one below in the sidebar", hint("next-session")),
      does("previous-session", "Previous session", "The one above in the sidebar", hint("previous-session")),
      ...(at?.isPanelOpen ? [does("next-tab", "Next tab", "", hint("next-tab")), does("previous-tab", "Previous tab", "", hint("previous-tab"))] : []),
      does("back", "Back", "", hint("back")), does("forward", "Forward", "", hint("forward")),
      does("memory", "Memory", "What Servo remembers", hint("memory"), () => place.toPage({ is: "memory" })),
      does("reflection", "Reflection", "What Servo learned from your sessions", hint("reflection"), () => place.toPage({ is: "reflection" })),
      does("usage", "Usage", "See what everything cost, by day and model", hint("usage"), () => place.toPage({ is: "usage" })),
      does("docs", "Servo documentation", "Opens in your browser", "", () => desk.host.openLink(DOCS)),
    ];
  }

  /** The one that Return takes. The first, until the owner chose another that is still there. */
  get at(): Hit | null {
    const { hits } = this;
    return hits.find((it) => it.id === this.chosen) ?? hits.find((it) => !it.isOld) ?? null;
  }
  choose(id: string) {
    if (this.at?.id === id) return;
    this.chosen = id;
    this.changed();
  }
  move(by: number) {
    const { hits } = this;
    const at = hits.findIndex((it) => it.id === this.at?.id);
    const next = hits[Math.min(Math.max(at + by, 0), hits.length - 1)];
    if (next) this.choose(next.id);
  }
}
