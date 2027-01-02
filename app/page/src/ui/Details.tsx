import { type ReactNode, useEffect, useState } from "react";
import type * as Servo from "servo-protocol";
import { type AgentDraft, NEW_AGENT, type Writes, draftOf as agentDraft } from "../model/own-agents";
import type { Finding } from "../model/own-packages";
import { type Part, backOf, offersOf, packageOf, partAt, powersOf, restOf, runsOf, skippedOf } from "../model/own-pages";
import { NEW_SERVER, type Pair, type ServerDraft, draftOf as serverDraft, logoOf, pasted, placeOf } from "../model/own-servers";
import { type Choice, type Group, type Row, modelsOf } from "../model/pages";
import { short, spelled } from "../model/seen";
import { Problem } from "../model/server";
import type { Settings } from "../model/settings";
import { effortName, sentence, told } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Wrong } from "./ProviderForm";
import { Groups } from "./SettingRows";
import { HERE } from "../model/system";

/** What each page here is given. */
interface Shown {
  settings: Settings;
  part: Part;
  go: (page: string) => void;
}

/** The page for one agent, server or Agent Plugin, or for a new one. */
export function Details(shown: Shown) {
  switch (shown.part.is) {
    case "agent": return <Agent {...shown} />;
    case "server": return <Server {...shown} />;
    case "server-edit": return <ServerForm {...shown} />;
    case "plugin": return <Plugin {...shown} />;
    case "plugin-review": return <Review {...shown} />;
  }
}

/** What is over such a page. */
export function titleOf({ is, name }: Part): string {
  if (name) return spelled(name);
  return is === "agent" ? "New agent" : is === "server-edit" ? "New MCP server" : "Add a plugin";
}

const Waiting = ({ label }: { label: string }) => (
  <Coming label={label} className="skel">
    {[[150, 110], [180, 130]].map((rows, n) => (
      <div key={n} className="card2">
        {rows.map((width) => <div key={width} className="srow"><Bar w={width} /><span style={{ marginLeft: "auto" }}><Bar w={96} /></span></div>)}
      </div>
    ))}
  </Coming>
);
const Gone = ({ what }: { what: string }) => <p className="none">This {what} is not there any more.</p>;

/** The button that ends a form, with what happens then beside it. */
const Ends = ({ note, children }: { note: string; children: ReactNode }) => (
  <div style={{ display: "flex", alignItems: "center", gap: 10, paddingLeft: 14 }}>
    <span className="p2" style={{ flex: 1, minWidth: 0, marginRight: 6, overflowWrap: "anywhere" }}>{note}</span>{children}
  </div>
);

/** The line that removes something, once it was asked again. */
export function Removing({ label, help, asks, says, name = "Remove", yes = name, also, run }: {
  label: string; help?: string | undefined; asks: string; says: string; name?: string; yes?: string; also?: { name: string; run: () => void } | undefined; run: () => void;
}) {
  const [isAsking, setAsking] = useState(false);
  const bad = { color: "var(--bad)" };
  return (
    <div className="card2">
      <div className="srow">
        <span style={{ flex: 1, minWidth: 0 }}>
          <span className="lb">{isAsking ? asks : label}</span>
          {(isAsking ? says : help) && <span className="hp">{isAsking ? says : help}</span>}
        </span>
        {isAsking ? (
          <>
            <button type="button" className="ch lt" autoFocus onClick={() => setAsking(false)}>Cancel</button>
            {also && <button type="button" className="ch lt" style={bad} onClick={also.run}>{also.name}</button>}
            <button type="button" className="ch lt" style={bad} onClick={run}>{yes}</button>
          </>
        ) : <button type="button" className="ch lt" onClick={() => setAsking(true)}>{name}…</button>}
      </div>
    </div>
  );
}

/** Runs one thing at a time, and keeps why it did not work. */
function useDoing() {
  const [isBusy, setBusy] = useState(false);
  const [problem, setProblem] = useState<Problem | null>(null);
  const does = async (run: () => Promise<void>) => {
    if (isBusy) return;
    setBusy(true);
    setProblem(null);
    try {
      await run();
    } catch (error) {
      setProblem(Problem.of(error));
    }
    setBusy(false);
  };
  return { isBusy, problem, does };
}

const choices = (names: Record<string, string>): Choice[] => Object.entries(names).map(([id, name]) => ({ id, name }));
const named = (settings: Settings, root: string | null) => (root === null ? null : settings.spaces.find((it) => it.root === root)?.name ?? "the project");

// Agents

const SAME = "same";
const EFFORTS = ["low", "medium", "high", "xhigh", "max"];

function Agent({ settings, part, go }: Shown) {
  const { root, name } = part;
  const { agents } = settings;
  const [old, setOld] = useState<Servo.AgentText | null>(null);
  const [draft, setDraft] = useState<AgentDraft | null>(name ? null : NEW_AGENT);
  const { isBusy, problem, does } = useDoing();
  const all = agents.of(root);
  const path = all?.find((it) => it.name === name)?.path;
  const isReady = settings.server.state.is === "ready";
  useEffect(() => {
    if (isReady && !all) void agents.read(root);
  }, [isReady, !all]);
  const load = () => does(async () => {
    const text = await agents.text(root, path!);
    setOld(text);
    setDraft(agentDraft(text));
  });
  useEffect(() => {
    if (path && !draft) void load();
  }, [path]);
  if (!draft) {
    if (problem) return <Wrong problem={problem} />;
    return all && !path ? <Gone what="agent" /> : <Waiting label="Reading the agent" />;
  }
  const set = (change: Partial<AgentDraft>) => setDraft({ ...draft, ...change });
  const id = draft.name.trim();
  const isTaken = !name && all?.some((it) => it.name === id);
  const isNamed = NAME.test(id);
  const model = settings.offers?.providers.flatMap((one) => one.models.map((each) => ({ id: `${one.name}/${each.id}`, each }))).find((one) => one.id === draft.model)?.each;
  const efforts = model?.efforts?.length ? model.efforts : EFFORTS;
  const leave = () => go(backOf(part));
  const groups: Group[] = [
    {
      name: "", rows: [
        ...(name ? [] : [{
          id: "name", label: "Name", control: { is: "text", at: draft.name, hint: "reviewer", set: (text) => set({ name: text }) },
          ...(id && !isNamed ? { warn: SPELLED } : isTaken ? { warn: "There is one with this name" } : {}),
        } satisfies Row]),
        { id: "about", label: "When to use it", control: { is: "text", at: draft.about, hint: "Reviews a diff for bugs. Use after a change is complete.", set: (about) => set({ about }) } },
      ],
    },
    {
      name: "In use", rows: [
        {
          id: "model", label: "Model",
          control: { is: "menu", at: draft.model || SAME, choices: modelsOf(settings, draft.model, { id: SAME, name: "Same as the session" }), set: (it) => set({ model: it === SAME ? "" : it }) },
        },
        {
          id: "effort", label: "Effort",
          control: {
            is: "menu", at: draft.effort || SAME, set: (it) => set({ effort: it === SAME ? "" : it }),
            choices: [{ id: SAME, name: "Same as the session" }, ...[...new Set([...efforts, ...(draft.effort ? [draft.effort] : [])])].map((it) => ({ id: it, name: effortName(it) }))],
          },
        },
        {
          id: "writes", label: "Can change files",
          control: { is: "segments", at: draft.writes, choices: choices({ yes: "Yes", worktree: "In a worktree", no: "No" }), set: (it) => set({ writes: it as Writes }) },
        },
        { id: "stop", label: "Stop it at", control: { is: "number", at: draft.stop, unit: "$", none: "No limit", from: 0, step: 1, set: (stop) => set({ stop }) } },
      ],
    },
    { name: "Instructions", rows: [{ id: "text", label: "Instructions", control: { is: "area", at: draft.text, hint: "What it should do, step by step, and what to leave alone", set: (text) => set({ text }) } }] },
  ];
  const save = () => does(async () => {
    await agents.save(root, draft, old);
    leave();
  });
  const where = old ? spelled(short(old.agent.path)) : `${root === null ? "~/.servo" : `${spelled(short(root))}/.servo`}/agents/${id || "name"}.md`;
  return (
    <>
      <Groups groups={groups} go={go} />
      {problem && <Wrong problem={problem} />}
      <Ends note={`Saved as ${where}. ${root === null ? "The terminal uses it too." : "Everyone who works on the project gets it."}`}>
        <button type="button" className="ch go" disabled={isBusy || !isNamed || isTaken || !draft.about.trim() || !draft.text.trim()} onClick={() => void save()}>{name ? "Save" : "Add agent"}</button>
      </Ends>
      {old && (
        <Removing
          label="Delete this agent" help="Its file goes too. Sessions that used it stay" name="Delete" asks={`Delete ${spelled(name)}?`} says={`${where} is deleted. This can’t be undone`}
          run={() => void does(async () => {
            await agents.remove(root, old);
            leave();
          })}
        />
      )}
    </>
  );
}
const NAME = /^[a-z][a-z0-9]*(-[a-z0-9]+)*$/;
const SPELLED = "Small letters, digits and single dashes, with a letter first";

// MCP servers

function useServer({ settings, part }: Shown) {
  const { servers } = settings;
  const { root, name } = part;
  const isReady = settings.server.state.is === "ready";
  const isRead = servers.of(root) !== null;
  useEffect(() => {
    if (isReady && !isRead) void servers.read(root);
  }, [isReady, isRead]);
  return { isRead, one: servers.find(root, name), problem: servers.problem(root) };
}

function Server(shown: Shown) {
  const { settings, part, go } = shown;
  const { servers } = settings;
  const { root, name } = part;
  const { isRead, one, problem } = useServer(shown);
  const [isWhole, setWhole] = useState(false);
  const saving = useDoing();
  if (!isRead) return problem ? <Wrong problem={problem} /> : <Waiting label="Reading the server" />;
  if (!one) return <Gone what="server" />;
  const looked = servers.looked(root, name);
  const { checked, isBusy, isSigningIn } = looked;
  const definition = (one.definition ?? {}) as { url?: string; oauth?: unknown };
  const waits = one.state === "needs_approval";
  const isWeb = definition.url !== undefined;
  const isFixed = one.fixed === true || !!one.package;
  const wantsIn = checked?.state === "needs_sign_in";
  const signs = isWeb && (one.signed_in || wantsIn || isSigningIn || definition.oauth !== undefined);
  const answers: Pick<Row, "label" | "help" | "bad"> = isBusy ? { label: "Connecting…" }
    : !checked ? { label: "Not checked yet", help: isWeb ? "Each session connects to it by itself" : "Each session starts it by itself" }
    : checked.state === "ready" ? { label: "It answers", help: "Checked just now. Each session connects to it by itself" }
    : wantsIn ? { label: "It answers, and wants you to sign in" }
    : { label: "It doesn’t answer", bad: checked.problem ? told({ message: sentence(spelled(checked.problem.message)), hint: sentence(spelled(checked.problem.hint)) }) : undefined };
  const bad = looked.problem ?? saving.problem;
  const groups: Group[] = [
    {
      name: "", rows: [
        waits ? {
          id: "on", label: "Off until you approve it", help: `${named(settings, root)} brings it. Look at what it runs or connects to first`,
          act: { name: "Approve", run: () => void saving.does(() => servers.save(root, serverDraft(name, one.definition), one)) },
        } : {
          id: "on", label: "Use this server", isFixed: isFixed || isBusy, help: isFixed ? "Decided where it is defined" : undefined,
          control: { is: "switch", on: one.state === "on", set: (on) => void servers.turn(root, name, on) },
        },
        ...(waits ? [] : [{ id: "answers", ...answers, act: { name: checked ? "Check again" : "Check", run: () => void servers.check(root, name) } }]),
        ...(!signs ? [] : [isSigningIn ? {
          id: "sign", label: "Waiting for your browser", help: "Sign in there, and come back", act: { name: "Cancel", run: () => servers.cancel(root, name) },
        } : one.signed_in && !wantsIn ? {
          id: "sign", label: "Signed in", help: `In your browser, kept on ${HERE}`, act: { name: "Sign out", run: () => void servers.signOut(root, name) },
        } : { id: "sign", label: one.signed_in ? "The sign-in ran out" : "Not signed in", act: { name: "Sign in…", run: () => void servers.signIn(root, name) } }]),
        isWeb ? {
          id: "place", label: spelled(placeOf(definition)), help: isFixed ? `Defined in ${spelled(short(one.file ?? ""))}` : "Address, headers, start and more", server: logoOf(definition),
          ...(isFixed ? {} : { act: { name: "Edit", go: partAt("server-edit", name, root) } }),
        } : {
          id: "place", label: "Program", code: spelled(placeOf(definition)), server: logoOf(definition), help: isFixed ? `Defined in ${spelled(short(one.file ?? ""))}` : undefined,
          ...(isFixed ? {} : { act: { name: "Edit", go: partAt("server-edit", name, root) } }),
        },
        ...(one.variables?.length ? [{ id: "variables", label: "Variables it reads", help: spelled(one.variables.join(", ")) }] : []),
      ],
    },
    ...offersOf(checked?.state === "ready" ? checked : { prompts: one.prompts ?? [], resources: one.resources ?? [] }, waits ? null : name, settings, isWhole, () => setWhole(!isWhole)),
  ];
  return (
    <>
      <Groups groups={groups} go={go} />
      {bad && <Wrong problem={bad} />}
      {!isFixed && (
        <Removing
          label="Remove this server" help={one.signed_in ? "You are signed out as well" : undefined} asks={`Remove ${spelled(name)}?`}
          says={root === null ? "Its settings and the secrets that Servo keeps for it are deleted" : "It goes from the settings of the project, for everyone"}
          run={() => void servers.remove(root, name).then((done) => done && go(backOf(part)))}
        />
      )}
    </>
  );
}

const WAITS = { 30: "30 seconds", 120: "2 minutes", 600: "10 minutes", 3600: "1 hour" };

function ServerForm(shown: Shown) {
  const { settings, part, go } = shown;
  const { servers } = settings;
  const { root, name } = part;
  const { isRead, one, problem: unread } = useServer(shown);
  const [draft, setDraft] = useState<ServerDraft | null>(name ? null : NEW_SERVER);
  /** The JSON that is pasted, or `null` while nobody wants to. */
  const [json, setJson] = useState<string | null>(null);
  const [checked, setChecked] = useState<Servo.McpChecked | null>(null);
  const [isWhole, setWhole] = useState(false);
  const { isBusy, problem, does } = useDoing();
  useEffect(() => {
    if (one && !draft) setDraft(serverDraft(name, one.definition));
  }, [one]);
  if (!draft) return unread ? <Wrong problem={unread} /> : isRead && !one ? <Gone what="server" /> : <Waiting label="Reading the server" />;

  const set = (change: Partial<ServerDraft>) => {
    setDraft({ ...draft, ...change });
    // What it said was of what was there before.
    setChecked(null);
  };
  const text = (id: string, label: string, at: string, change: (text: string) => void, hint?: string, help?: string, isSecret = false): Row =>
    ({ id, label, help, control: { is: "text", at, set: change, isSecret, ...(hint ? { hint } : {}) } });
  const pairs = (of: "headers" | "variables", label: string, hint: string, help: string): Row[] => [
    ...draft[of].map((it, n): Row => ({
      id: `${of} ${n}`, label,
      control: {
        is: "pair", name: it.name, value: it.value, hint, isSecret: it.isSecret, isKept: it.isSecret && it.was !== undefined && !it.value,
        set: (to) => set({ [of]: draft[of].flatMap((other, at) => (at !== n ? [other] : to ? [{ ...other, ...to }] : [])) }),
      },
    })),
    {
      id: `add ${of}`, icon: "plus", label: draft[of].length ? `Another ${label.toLowerCase()}` : label, help: draft[of].length ? undefined : help,
      act: { name: "Add", run: () => set({ [of]: [...draft[of], { name: "", value: "", isSecret: true } satisfies Pair] }) },
    },
  ];
  const id = draft.name.trim();
  const isNamed = NAME.test(id) && id.length <= 28;
  const isTaken = !name && !!servers.of(root)?.some((it) => it.name === id);
  const isWeb = draft.kind === "web";
  const isUrl = /^https?:\/\/[^\s/]/.test(draft.url.trim());
  const isPlain = draft.url.trim().startsWith("http://");
  const isWhole1 = isNamed && !isTaken && (isWeb ? isUrl && (!draft.hasOwnApp || !!draft.clientId.trim()) && (!draft.port.trim() || /^\d+$/.test(draft.port.trim())) : !!draft.command.trim());
  const fill = (from: string) => {
    const it = pasted(from);
    setJson(it ? null : from);
    if (it) set({ ...it, name: it.name || draft.name });
  };
  const groups: Group[] = [
    {
      name: "", rows: [
        ...(name ? [] : [{
          ...text("name", "Name", draft.name, (to) => set({ name: to }), "errors"),
          ...(id && !isNamed ? { warn: id.length > 28 ? "At most 28 letters" : SPELLED } : isTaken ? { warn: "There is one with this name" } : {}),
        }]),
        { id: "kind", label: "Where it runs", control: { is: "segments", at: draft.kind, choices: choices({ web: "On the web", mac: `On ${HERE}` }), set: (to) => set({ kind: to as ServerDraft["kind"] }) } },
        ...(name ? [] : [
          { id: "json", label: "Fill this in from its JSON", help: "Most servers show it in their instructions", act: { name: json === null ? "Paste" : "Cancel", run: () => setJson(json === null ? "" : null) } },
          ...(json === null ? [] : [{ id: "json text", label: "JSON", control: { is: "area", isCode: true, at: json, hint: '{ "mcpServers": { … } }', set: fill } } satisfies Row]),
          ...(json?.trim() ? [{ id: "json bad", label: "This has no server that Servo can read", help: "Paste the whole text, with its braces" }] : []),
        ]),
      ],
    },
    ...(isWeb ? [
      {
        name: "Connection", rows: [
          text("url", "Address", draft.url, (url) => set({ url }), "https://mcp.example.com"),
          { id: "type", label: "Protocol", control: { is: "menu", at: draft.isSse ? "sse" : "http", choices: choices({ http: "Streamable HTTP", sse: "SSE, for older servers" }), set: (to) => set({ isSse: to === "sse" }) } },
          ...(isPlain || draft.isPlain ? [{ id: "plain", label: "Allow without encryption", help: "Only for a server on your own network", control: { is: "switch", on: draft.isPlain, set: (on) => set({ isPlain: on }) } } satisfies Row] : []),
        ],
      } satisfies Group,
      {
        name: "Signing in", rows: [
          { id: "auth", label: "Sign in", control: { is: "menu", at: draft.hasOwnApp ? "own" : "asks", choices: choices({ asks: "When the server asks", own: "With your own app" }), set: (to) => set({ hasOwnApp: to === "own" }) } },
          ...(draft.hasOwnApp ? [
            text("client", "Client ID", draft.clientId, (clientId) => set({ clientId })),
            text("secret", "Client secret", draft.clientSecret.value, (value) => set({ clientSecret: { ...draft.clientSecret, value } }), draft.clientSecret.was === undefined ? "None" : "Stays as it is", undefined, true),
            text("scopes", "Scopes", draft.scopes, (scopes) => set({ scopes }), "read:issues"),
            text("port", "Callback port", draft.port, (port) => set({ port }), "Any free one", "If your app names a fixed one"),
          ] : []),
        ],
      } satisfies Group,
      { name: "Headers", rows: pairs("headers", "Header", "Name", "Sent with every request, a key for example") },
    ] : [
      {
        name: "Program", rows: [
          text("command", "Command", draft.command, (command) => set({ command }), "npx"),
          text("args", "Arguments", draft.args, (args) => set({ args }), "-y errors-mcp@1.2.0"),
          text("folder", "Folder", draft.folder, (folder) => set({ folder }), "The session’s folder"),
        ],
      },
      { name: "Variables", rows: pairs("variables", "Variable", "NAME", "Given only to this server") },
    ]),
    {
      name: "In sessions", rows: [
        text("about", "What it is for", draft.about, (about) => set({ about }), "Errors from production", "Tells the model when to use it"),
        { id: "start", label: "Start", control: { is: "menu", at: draft.isEager ? "eager" : "lazy", choices: choices({ lazy: "When it is first needed", eager: "With the session" }), set: (to) => set({ isEager: to === "eager" }) } },
        {
          id: "wait", label: "Give up on a call after",
          control: {
            is: "menu", at: String(draft.wait), set: (to) => set({ wait: Number(to) }),
            choices: [...(String(draft.wait) in WAITS ? [] : [{ id: String(draft.wait), name: `${draft.wait} seconds` }]), ...choices(WAITS)],
          },
        },
      ],
    },
  ];
  const connect = () => does(async () => setChecked(await servers.tries(root, draft)));
  const save = () => does(async () => {
    await servers.save(root, draft, one);
    go(checked?.state === "needs_sign_in" || name ? partAt("server", id, root) : backOf(part));
  });
  const why = checked?.problem && new Problem(spelled(checked.problem.message), spelled(checked.problem.hint));
  const isIn = checked?.state === "ready" || checked?.state === "needs_sign_in";
  const note = name ? "Open sessions connect again with the new settings."
    : checked?.state === "ready" ? "It answers. This is what it offers."
    : checked?.state === "needs_sign_in" ? "It answers, and wants you to sign in once it is added."
    : checked ? "You can add it anyway, and check it later."
    : `Servo ${isWeb ? "connects" : "starts it"} first, and shows what the server offers before anything is saved. ${root === null ? "Secrets stay out of the settings file." : `It is saved in the project, for everyone who works on it. Secrets stay on ${HERE}.`}`;
  return (
    <>
      <Groups groups={groups} go={go} />
      {checked?.state === "ready" && <Groups groups={offersOf(checked, null, settings, isWhole, () => setWhole(!isWhole))} go={go} />}
      {(problem ?? (isIn ? null : why)) && <Wrong problem={(problem ?? why)!} />}
      <Ends note={note}>
        {!name && checked && !isIn && <button type="button" className="ch lt" disabled={isBusy} onClick={() => void save()}>Add anyway</button>}
        {name || isIn ? <button type="button" className="ch go" disabled={isBusy || !isWhole1} onClick={() => void save()}>{name ? "Save" : "Add server"}</button>
        : <button type="button" className="ch go" disabled={isBusy || !isWhole1} onClick={() => void connect()}>{isBusy ? "Connecting…" : checked ? "Try again" : "Connect"}</button>}
      </Ends>
    </>
  );
}

// Agent Plugins

function Plugin({ settings, part, go }: Shown) {
  const { packages } = settings;
  const [finding, setFinding] = useState<Finding | null>(null);
  const { isBusy, problem, does } = useDoing();
  if (!packages.all) return packages.problem ? <Wrong problem={packages.problem} /> : <Waiting label="Reading the Agent Plugin" />;
  const one = packages.find(part.name);
  if (!one) return <Gone what="Agent Plugin" />;
  const looks = () => void does(async () => {
    const found = await packages.update(part.name);
    if (found.is === "none") setFinding(found);
    else go(partAt("plugin-review", part.name));
  });
  const remove = (saved: boolean) => void packages.remove(part.name, saved).then((done) => done && go(backOf(part)));
  return (
    <>
      {one.about.description && <p className="p2" style={{ margin: "0 14px -8px" }}>{spelled(one.about.description)}</p>}
      <Groups groups={packageOf(settings, one, { finding, looks, isLooking: isBusy })} go={go} />
      {problem && <Wrong problem={problem} />}
      <Removing
        label="Remove this Agent Plugin" asks={`Remove ${spelled(part.name)}?`}
        says={one.saved ? "Its programs saved something of their own, which can stay or go with it" : "Its files are deleted. You can add it again"}
        also={one.saved ? { name: "Remove all of it", run: () => remove(true) } : undefined} yes={one.saved ? "Keep what it saved" : "Remove"} run={() => remove(false)}
      />
    </>
  );
}

/** What a new Agent Plugin, or another version of one, would do. Nothing of it runs before the owner approves it. */
function Review({ settings, part, go }: Shown) {
  const { packages } = settings;
  const { name } = part;
  const [source, setSource] = useState("");
  const [several, setSeveral] = useState<Servo.ListedPackage[]>([]);
  const [chosen, setChosen] = useState("");
  const [finding, setFinding] = useState<Finding | null>(null);
  const [given, setGiven] = useState<ReadonlySet<string>>(new Set());
  const [installs, setInstalls] = useState(false);
  const { isBusy, problem, does } = useDoing();
  const isReady = settings.server.state.is === "ready";
  const installed = name ? packages.find(name) : null;

  const look = (one?: string) => does(async () => {
    const found = await packages.look(source.trim(), one);
    if (found.is === "several") setSeveral(found.packages);
    else setFinding(found);
  });
  useEffect(() => {
    if (!isReady || !installed || finding) return;
    void does(async () => {
      const found = await packages.update(name);
      // Parts that were never approved are in the version that is there.
      const isPart = typeof installed.state === "object";
      setFinding(found.is === "none" && isPart ? await packages.look(installed.about.from, name) : found);
    });
  }, [isReady, !installed]);

  const back = () => go(backOf(part));
  if (name && !installed) return packages.all ? <Gone what="Agent Plugin" /> : <Waiting label="Reading the Agent Plugin" />;
  if (name && !finding) return problem ? <Wrong problem={problem} /> : <Waiting label="Looking for its newest version" />;

  const one = finding?.is === "one" ? finding : null;
  const about = one?.about;
  const difference = one?.difference;
  const before = difference && !difference.restores ? difference.before : undefined;
  const reads = (at: string) => {
    setSource(at);
    setFinding(null);
    setSeveral([]);
    setChosen("");
  };
  const files = difference?.files ?? [];
  const version = about && [about.version && `Version ${spelled(about.version)}`, spelled(about.at)].filter(Boolean).join(", ");
  const groups: Group[] = [
    {
      name: "", rows: [
        ...(name ? [] : [{
          id: "source", label: "Source", help: "GitHub, a Git address or a folder", control: { is: "text", at: source, hint: "acme/agent-plugins", set: reads },
        } satisfies Row]),
        ...(several.length ? [{
          id: "which", label: "Agent Plugin", help: chosen ? undefined : `${several.length} are there`,
          control: {
            is: "menu", at: chosen, choices: several.map((it) => ({ id: it.about.name, name: spelled(it.about.name) })),
            set: (to) => { setChosen(to); setFinding(null); void look(to); },
          },
        } satisfies Row] : []),
        ...(finding?.is === "none" ? [{ id: "none", label: finding.why }] : []),
        ...(about ? [{ id: "version", icon: "toy-brick", label: spelled(about.name), help: [version, spelled(short(about.from))].filter(Boolean).join(", ") } satisfies Row] : []),
        ...(difference?.restores ? [{ id: "restores", label: "Gets the files back that you approved", help: "What changed in them is thrown away" }] : []),
        ...(difference?.moved_from ? [{ id: "moved", label: "It comes from another place now", warn: `Before, it was ${spelled(difference.moved_from)}` }] : []),
      ],
    },
    ...(about ? [
      { name: "What it runs outside the sandbox", rows: runsOf(about, before, !!difference || !name) },
      { name: "What it can do in your sessions", rows: powersOf(about, before) },
      ...(about.harness ? [{ name: "What it adds", rows: restOf(about) }] : []),
      {
        name: "It asks for", rows: [
          ...(about.variables ?? []).filter((it) => !it.given).map((it): Row => ({
            id: `give ${it.name}`, label: spelled(it.name), isCode: true,
            help: `${it.in_environment ? "Set in your shell" : "Not set in your shell"}${it.has_default ? "" : about.harness ? ". Without it, some of it may not work" : ". Without it, what asks for it doesn’t start"}`,
            ...(it.in_environment ? {
              control: { is: "switch", on: given.has(it.name), set: (on) => setGiven(new Set([...given].filter((other) => other !== it.name).concat(on ? [it.name] : []))) },
            } : {}),
          })),
          ...(about.npm?.length ? [{
            id: "npm", label: about.npm.length === 1 ? "Install its npm package" : `Install its ${about.npm.length} npm packages`,
            help: "At the exact versions of its lockfile. None of their code runs meanwhile", control: { is: "switch", on: installs, set: setInstalls },
          } satisfies Row] : []),
        ],
      },
      { name: "It also brings", rows: about.harness ? [] : restOf(about) },
      {
        name: files.length === 1 ? "1 file changed" : `${files.length} files changed`, rows: files.length ? [
          ...files.slice(0, MOST).map(({ file }): Row => ({ id: `file ${file.path}`, label: spelled(file.path), isCode: true, text: file.counts ? `+${file.counts.added} −${file.counts.removed}` : undefined })),
          ...(files.length > MOST ? [{ id: "files", label: `And ${files.length - MOST} more` }] : []),
        ] : [],
      },
      { name: "Left out", rows: skippedOf(about) },
    ] satisfies Group[] : []),
  ];
  const approve = () => does(async () => {
    await packages.approve(one!.seen, [...given], installs);
    back();
  });
  return (
    <>
      <Groups groups={groups} go={go} />
      {problem && <Wrong problem={problem} />}
      {one ? (
        <Ends note={`${difference?.restores ? "Then it is on again" : name ? "What you approved before stays until then" : "Nothing of it has run yet"}. If any of this changes later, you are asked again.`}>
          <button type="button" className="ch go" disabled={isBusy} onClick={() => void approve()}>{difference?.restores ? "Get them back" : name ? "Approve" : "Approve and add"}</button>
        </Ends>
      ) : finding === null && !name && (
        <Ends note={isBusy ? "Getting it. That can take a moment." : "Servo gets it and shows what it would run. Nothing starts before you approve it."}>
          <button type="button" className="ch go" disabled={isBusy || !source.trim() || (several.length > 0 && !chosen)} onClick={() => void look(chosen || undefined)}>{isBusy ? "Looking…" : "Look at it"}</button>
        </Ends>
      )}
    </>
  );
}
/** So many of the files that changed are shown. */
const MOST = 12;
