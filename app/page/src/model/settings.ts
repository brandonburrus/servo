import type * as Servo from "servo-protocol";
import { Profiles } from "./browser/profiles";
import { Browsers } from "./browsers";
import type { Host, Standing } from "./host";
import { GitHub } from "./github";
import { type Listener, Problem, Server } from "./server";
import { setHome } from "./seen";
import { type Own, ownSpaces } from "./sidebar";
import { Store } from "./store";
import { OwnAgents } from "./own-agents";
import { OwnPackages } from "./own-packages";
import { ProjectConfigs } from "./project-config";
import { OwnSkills } from "./own-skills";
import { OwnServers } from "./own-servers";
import { OwnWidgets } from "./own-widgets";
import { OwnThemes } from "./themes";
import { Stored } from "./stored";

export type Json = Servo.JsonValue;
export type Rule = "allow" | "ask" | "deny";
type Rules = Record<string, Rule | { read?: Rule; write?: Rule }>;
export type RuleKind = "commands" | "read" | "write";

/** Only the owner's config has these until the app is released. */
const APART = "experimental.";

/** Servo's settings, as the window for them shows and changes them. It has a `servo rpc` of its own. */
export class Settings extends Store implements Listener {
  readonly server: Server;
  readonly github: GitHub;
  readonly widgets: OwnWidgets;
  readonly agents: OwnAgents;
  readonly packages: OwnPackages;
  readonly skills: OwnSkills;
  readonly projects: ProjectConfigs;
  readonly themes: OwnThemes;
  readonly servers: OwnServers;
  readonly stored: Stored;
  /** Why Servo can't say what its settings are. */
  problem: Problem | null = null;
  app: Servo.AppSettings | null = null;
  offers: Servo.ModelOffers | null = null;
  providers: Servo.ConfiguredProvider[] | null = null;
  /** The workspaces that the owner opened in the app. */
  spaces: Servo.Workspace[] = [];
  /** The models that can check commands in `Auto`. */
  reviewers: Servo.ReviewerChoice[] = [];
  /** `null` until it was asked for and read, which can take seconds. */
  usage: Servo.UsageReport | null = null;
  /** Whether macOS lets the app show notices. */
  notices: Standing | null = null;
  /** Who is signed in, where the page is in a browser. */
  readonly browsers: Browsers | null;
  /** What the app's browser holds, where the app has one. */
  readonly profiles: Profiles | null;
  fonts = { text: [] as string[], code: [] as string[] };

  private settings = new Map<string, Servo.ConfigSetting>();
  /** Why the last change of a setting was refused, by its key. */
  private refusals = new Map<string, Problem>();
  private writing: Promise<unknown> = Promise.resolve();
  private changes = 0;
  private offering = 0;
  private isCounting = false;
  private reading: Promise<void> | null = null;

  constructor(readonly host: Host) {
    super();
    this.server = new Server(host);
    this.server.listener = this;
    this.github = new GitHub(this.server, host, () => host.settingsChanged());
    const isOther = () => host.settingsChanged();
    const changed = () => this.changed();
    this.widgets = new OwnWidgets(this.server, isOther, changed);
    this.agents = new OwnAgents(this.server, isOther, changed);
    this.packages = new OwnPackages(this.server, isOther, changed);
    this.skills = new OwnSkills(this.server, isOther, changed);
    this.projects = new ProjectConfigs(this.server, isOther, changed);
    this.themes = new OwnThemes(this.server, changed);
    this.servers = new OwnServers(this.server, (url) => host.openLink(url), isOther, changed);
    this.stored = new Stored(this.server, isOther, changed);
    this.profiles = host.chromium && host.panel ? new Profiles(this.server, host.panel, () => this.changed()) : null;
    this.browsers = host.browsers ? new Browsers(host.browsers, () => this.changed()) : null;
  }

  /** What the owner picks in the menus of the app, for the window as it is now. */
  hears(heard: (name: string) => void) {
    if (!this.picked) this.host.picks((name) => this.picked!(name));
    this.picked = heard;
  }
  private picked: ((name: string) => void) | null = null;
  private isStarted = false;
  /** Once somebody looks at them. Servo stays when their window is closed, so that the next time all of it is there at once. */
  begins() {
    if (this.isStarted) return;
    this.isStarted = true;
    void this.start();
  }

  start() {
    void this.host.fonts().then((it) => {
      this.fonts = it;
      this.changed();
    }, () => {});
    // The owner can change it in the settings of macOS, and comes back from there.
    this.host.fronts((is) => {
      if (!is) return;
      void this.host.notifying().catch(() => null).then((it) => this.standsAs(it));
      // So does one who picked repositories on GitHub.
      if (this.github.isSignedIn && this.server.state.is === "ready") void this.github.read();
    });
    return this.server.start();
  }

  isReady() {
    if (this.server.state.is === "ready") setHome(this.server.state.welcome.user_home ?? "");
    void this.read();
    if (this.isCounting) this.readUsage();
    if (this.profiles?.all) void this.profiles.read();
  }
  told(method: string, params: unknown) {
    if (method === "github.signed_in") this.github.told(params as Servo.GitHubSignedIn);
    if (method === "mcp.signed_in") this.servers.signedIn(params as Servo.McpSignedIn);
    if (method === "workspaces.changed") void this.readSpaces();
  }
  /** No session is open here that could ask. */
  asked() {
    return false;
  }
  lost() {
    this.reading = null;
    this.github.cancel();
    this.servers.lost();
  }

  get isRead() {
    return this.settings.size > 0;
  }

  /** Read everything again, as when the owner comes back and may have changed it elsewhere. */
  read(): Promise<void> {
    this.reading ??= this.readNow().finally(() => {
      this.reading = null;
    });
    return this.reading;
  }

  private async readNow() {
    const { server } = this;
    if (server.state.is !== "ready") return;
    try {
      for (;;) {
        await this.writing;
        const before = this.changes;
        const [list, app, providers] = await Promise.all([
          server.ask("config.list", {}), server.ask("config.app", {}), server.ask("providers.list", {}),
        ]);
        // What was changed meanwhile must not jump back.
        if (before !== this.changes) continue;
        this.settings = new Map(list.settings.map((it) => [it.key, it]));
        this.app = app;
        this.providers = providers.providers;
        this.problem = null;
        this.changed();
        break;
      }
    } catch (error) {
      const problem = Problem.of(error);
      if (problem.code === "gone") return;
      this.problem = problem;
      this.changed();
    }
    void this.readModels();
    void this.readSpaces();
    void this.widgets.read();
    void this.agents.read();
    void this.packages.read();
    void this.skills.read();
    void this.themes.read();
    void this.servers.read();
    void this.browsers?.read();
  }

  /** The app keeps which ones there are, and Servo what each is called and how it looks. */
  private async readSpaces() {
    try {
      const [kept, { workspaces }] = await Promise.all([this.host.read("workspaces"), this.server.ask("workspaces.list", {})]);
      const own = JSON.parse(kept ?? "{}") as Partial<Own>;
      this.spaces = ownSpaces({ roots: own.roots ?? [] }, workspaces);
      this.changed();
    } catch {
      // What was there stays, and the next reading may do better.
    }
  }
  /** Change what a workspace is called or how it looks. An empty text is what it is by itself. */
  dress(root: string, change: { name?: string; icon?: string; color?: string }) {
    const key = `workspace/${root}`;
    this.refusals.delete(key);
    if (change.name !== "") this.spaces = this.spaces.map((it) => (it.root === root ? { ...it, ...change } : it));
    this.changed();
    const set = () => this.server.call("workspaces.set", { root, ...change }, (it) => {
      if (it instanceof Problem) {
        this.refusals.set(key, it);
        this.changed();
      }
      void this.readSpaces();
    });
    // This window has a Servo of its own, which only knows of a folder without sessions once it is told.
    this.server.call("folders.open", { path: root }, set);
  }

  private standsAs(notices: Standing | null) {
    this.notices = notices;
    this.changed();
  }
  async allowNotices() {
    this.standsAs(await this.host.allowNotices().catch(() => null));
  }

  /** Each is shown once it is there, since asking a provider for its models can take a while. */
  async readModels() {
    const mine = (this.offering += 1);
    const show = (take: () => void) => {
      if (mine !== this.offering) return;
      take();
      this.changed();
    };
    await Promise.allSettled([
      this.server.ask("models.list", {}).then((it) => show(() => (this.offers = it))),
      // One of a provider that is not added yet would need its key first.
      this.server.ask("providers.reviewers", {}).then((it) => show(() => (this.reviewers = it.choices.filter((one) => !one.setup)))),
    ]);
  }

  readUsage() {
    this.isCounting = true;
    this.server.call("usage", {}, (it) => {
      if (it instanceof Problem) return;
      this.usage = it;
      this.changed();
    });
  }

  // Values

  /** What counts, wherever it comes from. */
  value(key: string): Json | undefined {
    const it = this.settings.get(key);
    return it?.overridden?.value ?? it?.set ?? it?.default ?? undefined;
  }
  /** What the owner's own config has. */
  own = (key: string): Json | undefined => this.settings.get(key)?.set ?? undefined;
  /** What decides the setting in place of the owner's config. */
  decidedBy = (key: string): string | undefined => this.settings.get(key)?.overridden?.source;
  /**
   * What to call a provider. One of a known kind that the owner gave a name of its own goes by that, since
   * there may be another of its kind.
   */
  called(name: string): string {
    const one = this.providers?.find((it) => it.name === name);
    const shown = this.offers?.providers.find((it) => it.name === name)?.display_name;
    if (shown && shown !== one?.title) return shown;
    return (one?.preset === name && one.title) || (one ? name : (shown ?? name));
  }
  /** Whether a session that is open keeps what it had. */
  isForNew = (key: string) => this.settings.get(key)?.apply === "next_session";
  refusal = (key: string): Problem | undefined => this.refusals.get(key);

  // Changing

  /** Show `value` at once, and take it back when Servo refuses it. `null` removes the setting. */
  set(key: string, value: Json | null) {
    const old = this.settings.get(key);
    // One that turns a plugin off is only listed once it is set.
    if (old || key.endsWith(".disabled")) this.settings.set(key, { about: "", apply: "reload", kind: "switch", ...old, key, set: value });
    this.save(key, () =>
      value === null ? this.server.ask("config.unset", { key }) : this.server.ask("config.set", { key, value }),
    );
  }

  /** One of the settings of apps. */
  setApp<K extends "bash_verbosity" | "transcript_verbosity">(name: K, value: Servo.AppSettings[K]) {
    if (this.app) this.app = { ...this.app, [name]: value };
    const key = `app.${name}`;
    const path = this.settings.has(key) ? key : APART + key;
    this.save(key, () => this.server.ask("config.set", { key: path, value }));
  }

  /** The model of new sessions, as `provider/model`, with its effort. */
  setModel(model: string, effort?: string) {
    if (this.offers)
      this.offers = {
        ...this.offers, default: model,
        providers: this.offers.providers.map((it) => ({
          ...it,
          models: it.models.map((one) =>
            effort && `${it.name}/${one.id}` === model ? { ...one, effort } : one),
        })),
      };
    this.save("model.default", () =>
      this.server.ask("models.set_default", { model, ...(effort ? { effort } : {}) }), true);
  }

  /** The form has saved a provider, or another key for one. */
  providerSaved() {
    this.changes += 1;
    this.host.settingsChanged();
    void this.read();
  }

  removeProvider(name: string) {
    this.providers = this.providers?.filter((it) => it.name !== name) ?? null;
    this.save("providers", () => this.server.ask("providers.remove", { name }), true);
  }

  private save(key: string, run: () => Promise<unknown>, reads = false) {
    this.changes += 1;
    this.refusals.delete(key);
    this.changed();
    const done = this.writing.then(run);
    this.writing = done.then(
      () => {
        this.host.settingsChanged();
        if (reads) void this.read();
      },
      (error) => {
        this.refusals.set(key, Problem.of(error));
        this.changes += 1;
        void this.read();
      },
    );
  }

  // Rules

  private rulesOf = (at: "commands" | "files") => (this.own(`permissions.${at}`) ?? {}) as Rules;

  /** The owner's rules, each for a command, or for reading or changing files. */
  get rules(): { kind: RuleKind; glob: string; rule: Rule }[] {
    const files = Object.entries(this.rulesOf("files")).flatMap(([glob, it]) => {
      const { read, write } = typeof it === "string" ? { read: undefined, write: it } : it;
      return [
        ...(read ? [{ kind: "read" as const, glob, rule: read }] : []),
        ...(write ? [{ kind: "write" as const, glob, rule: write }] : []),
      ];
    });
    const commands = Object.entries(this.rulesOf("commands"));
    return [...commands.map(([glob, rule]) => ({ kind: "commands" as const, glob, rule: rule as Rule })), ...files];
  }

  /** Set a rule, or take it away with `null`. What the glob says of other things stays. */
  setRule(kind: RuleKind, glob: string, rule: Rule | null) {
    const at = kind === "commands" ? "commands" : "files";
    const rules = { ...this.rulesOf(at) };
    if (kind === "commands") {
      if (rule) rules[glob] = rule;
      else delete rules[glob];
    } else {
      const old = rules[glob];
      const both = { ...(typeof old === "string" ? { write: old } : old) };
      if (rule) both[kind] = rule;
      else delete both[kind];
      if (both.read) rules[glob] = both;
      else if (both.write) rules[glob] = both.write;
      else delete rules[glob];
    }
    this.set(`permissions.${at}`, Object.keys(rules).length ? (rules as Json) : null);
  }

  get hosts(): string[] {
    return (this.own("sandbox.network.allow") ?? []) as string[];
  }
  setHosts(hosts: string[]) {
    this.set("sandbox.network.allow", hosts.length ? [...new Set(hosts)] : null);
  }
}
