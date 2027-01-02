import { type ReactNode, useEffect, useState } from "react";
import type * as Servo from "servo-protocol";
import guides from "../design/guides.json";
import ui from "../design/ui.json";
import { callIn } from "../model/calls";
import { type Colored, colored, inked } from "../model/colors";
import { commandOf } from "../model/commands";
import type { Conversation } from "../model/conversation";
import { languageOf } from "../model/diff";
import { type Called, type Mention, placed } from "../model/mention";
import { bytesOf } from "../model/pictures";
import type { Ref } from "../model/refs";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { sized } from "../model/words";
import { aboutOf, countOf } from "./About";
import { CallIcon } from "./CallIcon";
import { Bar, Coming } from "./Coming";
import { FileIcon } from "./FileIcon";
import { Line, SpaceIcon } from "./icons";
import { CardAt, tips } from "./LinkCard";
import { PullIcon } from "./PullParts";
import { showsCard } from "./PullLinks";
import { MARKS } from "./Sidebar";

/** The card under a name in a message: what it stands for, before a click. */

/** How many lines of a file it shows. */
const LINES = 9;
/** How many lines before them are read for their colors. All of a long file would take too long. */
const BEFORE = 200;

/** Open the card about `mention` at `it`. It answers whether there is one. */
export function showsMention(it: Element, mention: Mention, at: Conversation): boolean {
  const { ref, called, path, isFolder, held, isTerminal } = mention;
  if (ref?.link) return showsCard(it, ref.link, at);
  if (called) return showsCalled(it, called, at);
  if (ref?.session) {
    const id = ref.session;
    if (!at.desk.item(id)) return false;
    tips.enter({ it, of: mention, draw: () => <SessionCard it={it} id={id} at={at} /> }, () => void at.desk.manage.about(id));
  } else if (ref?.issue?.title) tips.enter({ it, of: mention, draw: () => <IssueCard it={it} of={ref} /> });
  else if (ref || isFolder || isTerminal || (path === null && !held)) return false;
  else {
    const read = once(() => told(mention, at));
    tips.enter({ it, of: mention, draw: () => <FileCard it={it} mention={mention} read={read} /> }, read);
  }
  return true;
}

export function showsCalled(it: Element, called: Called, at: Conversation): boolean {
  const read = once(() => calledIn(called, at));
  tips.enter({ it, of: called, draw: () => <CalledCard it={it} called={called} read={read} at={at} /> }, read);
  return true;
}

/** `read` the first time, and its answer from then on. What can't be read is null. */
function once<T>(read: () => Promise<T>): () => Promise<T | null> {
  let reading: Promise<T | null> | null = null;
  return () => (reading ??= read().catch(() => null));
}
/** What `read` answers, and nothing until it does. */
function useRead<T>(read: () => Promise<T | null>): T | null | undefined {
  const [found, setFound] = useState<T | null>();
  useEffect(() => {
    let isHere = true;
    void read().then((it) => isHere && setFound(it));
    return () => void (isHere = false);
  }, [read]);
  return found;
}
const Reads = ({ label }: { label: string }) => <Coming label={label} className="lkw">{[120, 210, 150].map((w) => <div key={w}><Bar w={w} /></div>)}</Coming>;

interface Told {
  /** Where a picture is, and whether others use it too. */
  picture?: { url: string; isLent: boolean } | { data: string; type: string };
  bytes?: number;
  shown?: { first: number; lines: Colored[][]; all: number };
}

/** What is in the file that `mention` names. */
async function told({ held, path, lines }: Mention, at: Conversation): Promise<Told> {
  if (held) {
    const it = await held.read();
    return it.is === "picture" ? { picture: { url: it.url, isLent: !!it.isLent } } : {};
  }
  const { content: { text, data_b64: data, media_type: type, bytes } } = await at.desk.server.ask("files.attach", { folder: at.cwd, path: path! });
  if (data && type?.startsWith("image/")) return { picture: { data, type }, bytes };
  if (!text) return { bytes };
  const all = text.replace(/\n$/, "").split("\n");
  const [first, last] = lines ?? [1, all.length];
  const to = Math.min(last, first - 1 + LINES);
  const from = Math.max(0, first - 1 - BEFORE);
  return { bytes, shown: { first, lines: colored(all.slice(from, to).join("\n"), languageOf(path!)).slice(first - 1 - from), all: all.length } };
}

function FileCard({ it, mention, read }: { it: Element; mention: Mention; read: () => Promise<Told | null> }) {
  const { name, path, lines, tip } = mention;
  const found = useRead(read);
  const [size, setSize] = useState("");
  const place = placed(path ?? name, lines);
  // What a reviewer said about the lines stands behind them.
  const rest = tip.startsWith(`${place}, `) ? tip.slice(place.length + 2) : "";
  const where = path === name || path === null ? "" : path;
  const url = usePicture(found?.picture);
  if (found?.picture) return (
    <CardAt it={it} label="About this picture" height={size}>
      {url && <img className="lkpic" src={url} alt="" onLoad={({ currentTarget: own }) => setSize(`${own.naturalWidth} × ${own.naturalHeight}`)} />}
      <b>{spelled(name)}</b>
      <Foot left={where} right={[size, found.bytes ? sized(found.bytes) : ""].filter(Boolean).join(", ")} />
    </CardAt>
  );
  const { shown } = found ?? {};
  const more = shown && (lines ? lines[1] - lines[0] + 1 : shown.all) - shown.lines.length;
  return (
    <CardAt it={it} label="About this file" height={found === undefined}>
      <b className="lkh"><FileIcon path={path ?? name} size={16} /><span>{spelled(name)}</span></b>
      {rest && <p className="lktext">{rest}</p>}
      {found === undefined ? <Reads label="Reading the file" /> : !!shown?.lines.length && (
        <pre className="lkcode">{shown.lines.map((parts, n) => <div key={n}><i>{shown.first + n}</i>{parts.map((one, n) => <span key={n} style={inked(one.color)}>{spelled(one.text)}</span>)}</div>)}</pre>
      )}
      <Foot left={where} right={more && more > 0 ? countOf(more, "more line") : lines ? (lines[1] > lines[0] ? `Lines ${lines[0]} to ${lines[1]}` : `Line ${lines[0]}`) : shown ? countOf(shown.all, "line") : ""} />
    </CardAt>
  );
}

/** Where the page finds the picture. WebKit takes none from a `data:` address here. */
function usePicture(it: Told["picture"]): string | null {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!it) return;
    const own = "url" in it ? it.url : URL.createObjectURL(new Blob([bytesOf(it.data)], { type: it.type }));
    setUrl(own);
    return () => { if (!("url" in it && it.isLent)) URL.revokeObjectURL(own); };
  }, [it]);
  return url;
}
const Foot = ({ left, right }: { left: string; right: string }) => (left || right ? <small className="lkf">{left && <span className="cut">{spelled(left)}</span>}{right && <span>{right}</span>}</small> : null);

type Own = { agent?: Servo.DefinedAgent; skill?: Servo.DefinedSkill; about: string };
/** What the files of a skill or an agent say about it, or else what Servo does. */
async function calledIn({ is, of }: Called, at: Conversation): Promise<Own> {
  const where = at.isChat ? {} : { cwd: at.cwd };
  if (is === "agent") {
    const { agents, programs } = await at.desk.server.ask("agents.list", where);
    const agent = agents.find((it) => it.name === of);
    return { ...(agent ? { agent } : {}), about: agent?.description ?? programs?.find((it) => it.name === of)?.description ?? "" };
  }
  const { skills } = await at.desk.server.ask("skills.list", where);
  const skill = skills.find((it) => it.name === of);
  return { ...(skill ? { skill } : {}), about: skill?.description ?? commandOf(at.desk.commandsFor(at), of)?.summary ?? "" };
}

const WHERE: Partial<Record<Servo.ConfigScope, string>> = { user: "Yours, in every project", project: "This project" };
const Fact = ({ name, children }: { name: string; children: ReactNode }) => <div><dt>{name}</dt><dd>{children}</dd></div>;

function CalledCard({ it, called: { is, name, of }, read, at }: { it: Element; called: Called; read: () => Promise<Own | null>; at: Conversation }) {
  const found = useRead(read);
  const manage = useStore(at.desk.manage);
  const isAgent = is === "agent";
  const { agent, skill, about } = found ?? {};
  const scope = (agent ?? skill)?.scope;
  // One of an Agent Plugin has its name before its own.
  const from = scope ? WHERE[scope] : of.includes(":") ? spelled(of.split(":")[0]!) : undefined;
  const facts = agent || skill?.argument_hint || from;
  return (
    <CardAt it={it} label={isAgent ? "About this agent" : "About this skill"} height={found === undefined}>
      <b className="lkh"><Line d={isAgent ? ui.bot : guides["scroll-text"]} size={16} color={isAgent ? "var(--agent)" : "var(--accent)"} /><span>{spelled(name)}</span></b>
      {found === undefined && <Reads label="Reading what it does" />}
      {about && <p className="lktext">{spelled(about)}</p>}
      {facts && (
        <dl>
          {agent && <Fact name="Model"><span className="cut">{agent.model ? spelled(manage.modelName(agent.model)) : "Same as the session"}</span></Fact>}
          {agent && <Fact name="Files">{agent.read_only ? "Only reads them" : agent.worktree ? "Changes them in a worktree" : "Can change them"}</Fact>}
          {skill?.argument_hint && <Fact name="Takes"><span className="cut">{spelled(skill.argument_hint)}</span></Fact>}
          {from && <Fact name="From"><span className="cut">{from}</span></Fact>}
        </dl>
      )}
      <small className="cut">{isAgent ? "@" : "/"}{spelled(of)}</small>
    </CardAt>
  );
}

function SessionCard({ it, id, at: { desk } }: { it: Element; id: string; at: Conversation }) {
  const manage = useStore(desk.manage);
  useStore(desk);
  const item = desk.item(id);
  const details = manage.known(id);
  useEffect(() => void manage.about(id), [id, manage.version, desk.version]);
  if (!item) return null;
  const own = aboutOf(desk, item, details);
  const space = desk.space(item.root);
  const call = callIn(desk, item);
  return (
    <CardAt it={it} label="About this session" height={!!details}>
      <b>{spelled(item.name)}</b>
      <p><span className="st">{call ? <CallIcon of={call.kind} /> : MARKS[item.mark ?? "finished"][0]}</span>{own.state}</p>
      {own.command && <code className="cmd clamp lkcmd">{spelled(own.command)}</code>}
      {own.text && <div className="hsay lksay">{own.isOwner && <span style={{ color: "var(--dim)" }}>You: </span>}{spelled(own.text)}</div>}
      <dl>
        <Fact name="Project"><span className="cut"><SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={14} /> {spelled(space.name)}</span></Fact>
        {item.branch && <Fact name="Branch"><span className="cut">{spelled(item.branch)}</span></Fact>}
        {item.pull && <Fact name="PR"><PullIcon of={item.pull} isMerging={item.pull.isMerging} size={15} /><span className="cut">#{item.pull.number} {spelled(item.pull.title)}</span></Fact>}
      </dl>
    </CardAt>
  );
}

const IssueCard = ({ it, of: { label, path, color, issue } }: { it: Element; of: Ref }) => (
  <CardAt it={it} label="About this issue">
    <b>{spelled(issue!.title)} <span className="lkn">{label}</span></b>
    <p className="lklast"><Line d={path} size={16} color={color} />{issue!.state === "open" ? "Open issue" : issue!.state === "closed" ? "Closed issue" : "Issue"}</p>
  </CardAt>
);
