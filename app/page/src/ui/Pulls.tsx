import type * as Servo from "servo-protocol";
import { type ReactNode, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import { excerptOf } from "../model/diff";
import type { Host } from "../model/host";
import type { Place } from "../model/place";
import type { Request } from "../model/fixes";
import {
  type Gate, type Happened, type Part, type PullMark, type Pulls as Repository, type Thread, activityOf, checkTone, checksSay, countOf, gatesOf, isOpen, isPending, lineOf, lookOf, named,
  peopleOf, plural, threadsOf, timeOf, toneOf,
} from "../model/pulls";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { type Node, treeOf } from "../model/tree";
import { filesOf } from "../model/undo";
import { ago, clock } from "../model/words";
import { Counts, OTHER, TWO } from "./Changes";
import { Again as Arrows, Bar, Coming, ComingRows } from "./Coming";
import { More } from "./Files";
import { FindInText } from "./FindInFile";
import { Icon, Ui } from "./icons";
import { Lines } from "./Lines";
import { Grow } from "./Parts";
import { PickedBar } from "./PickedBar";
import { Description, Labels, MergeRow, PullButton, Reviewers, WhyFailed } from "./PullEdit";
import { Face, FacesOf, Notes, PullIcon, Said, Stands, ThreadCard, When, AskToFix, askAbout, checkCount, nameOf } from "./PullParts";
import { OpenLink } from "./Rich";
import { IN_IT, type Mark, Tree, layAt, useSide, useTree } from "./Tree";

const age = (at: number) => (ago(at) === "now" ? "just now" : `${ago(at)} ago`);

/** How long a check took, or has run until now. */
function lasted(it: Servo.PullCheck) {
  const time = timeOf(it);
  return time === null ? "" : clock(time / 1000);
}

/** The pull requests of the project: all that are open, or one of them. */
export function Pulls({ at, place, host, isOpen: isShown, isWide }: { at: Conversation; place: Place; host: Host; isOpen: boolean; isWide: boolean }) {
  useStore(at);
  const all = useStore(at.repository);
  const view = useStore(at.pulls);
  const own = at.pull;
  const number = view.at(own);
  useEffect(() => (isShown ? all.watch(number) : undefined), [all, number, isShown]);
  // The list says which ones there are beside the session's own.
  useEffect(() => {
    if (isShown) void at.readMerge();
  }, [at, isShown, number, own?.state]);
  return number === null ? <List {...{ at, all, own }} /> : <FacesOf value={all.faces}><One key={number} {...{ at, place, host, all, own, number, isWide }} /></FacesOf>;
}

/** What went wrong the last time, over what was read before that. */
function Stale({ problem, readAt, again }: { problem: string | null; readAt: number; again: () => void }) {
  if (!problem) return null;
  return (
    <div className="stale" role="status">
      <Ui of="triangle-alert" size={15} color="var(--need)" />
      <span style={{ flex: 1, minWidth: 0 }}>{spelled(problem)}{readAt ? `${/[.!?]$/.test(problem) ? "" : "."} This was read ${age(readAt)}.` : ""}</span>
      <button type="button" className="tx tink" onClick={again}>Try again</button>
    </div>
  );
}

const Again = ({ isReading, press }: { isReading: boolean; press: () => void }) => (
  <button type="button" className="ib sm" aria-label="Read them again" title="Read them again" disabled={isReading} onClick={press}><Arrows isReading={isReading} /></button>
);

/** The shape of a pull request, and of its title when that isn't known yet. */
const ComingPull = ({ hasHead }: { hasHead: boolean }) => (
  <Coming label="Reading the pull request" className="skp">
    {!hasHead && <><Bar w="62%" h={16} /><Bar w="44%" /></>}
    <div className="skt">{[70, 84, 50, 60].map((w) => <Bar key={w} w={w} />)}</div>
    <div className="pcard skc"><div className="skr"><Bar w={22} h={22} /><Bar w={150} /></div><Bar w="92%" /><Bar w="74%" /></div>
    <div className="pcard skc">{[130, 104, 120].map((w) => <div key={w} className="skr"><Bar w={14} h={14} r={5} /><Bar w={w} /></div>)}</div>
  </Coming>
);

// All of them

/** So long the pointer stays on a row that is about to be clicked, and not on those it passes, in milliseconds. */
const RESTS = 120;
type Ahead = Pick<React.ComponentProps<"button">, "onPointerEnter" | "onPointerLeave">;

function List({ at, all, own }: { at: Conversation; all: Repository; own: PullMark | null }) {
  const { open } = all;
  const mine = open.find((it) => it.number === own?.number);
  const asks = open.filter((it) => it.asks_me && it !== mine);
  const rest = open.filter((it) => it !== mine && !asks.includes(it));
  const show = (it: { number: number }) => at.pulls.show(it.number);
  // One that the pointer rests on is read before the click.
  const rests = useRef<ReturnType<typeof setTimeout>>(undefined);
  const leave = () => clearTimeout(rests.current);
  const ahead = ({ number }: { number: number }) => ({
    onPointerEnter: () => { leave(); rests.current = setTimeout(() => all.readAhead(number), RESTS); }, onPointerLeave: leave,
  });
  useEffect(() => leave, []);
  return (
    <>
      <div className="lh prtop">
        <span className="lhs">{all.openAt > 0 && <span>{open.length ? `${open.length}${all.hasMore ? "+" : ""} open` : "None open"}</span>}</span>
        <span style={{ flex: 1 }} />
        <Again isReading={all.isReading} press={() => all.readOpen(true)} />
        {!(own && isPending(own.state)) && at.merge && <PullButton at={at} pull={null} />}
      </div>
      <Stale problem={all.problem} readAt={all.openAt} again={() => all.readOpen(true)} />
      <div className="scroll prs">
        {own && <Group name="This session">{mine ? <Row it={mine} press={() => show(mine)} ahead={ahead(mine)} isMerging={!!at.mergeOf(mine.number)?.on} /> : <Past it={own} press={() => show(own)} ahead={ahead(own)} />}</Group>}
        {asks.length > 0 && <Group name="Waiting for your review">{asks.map((it) => <Row key={it.number} it={it} press={() => show(it)} ahead={ahead(it)} />)}</Group>}
        {rest.length > 0 && <Group name={own || asks.length ? "Other open ones" : "Open"}>{rest.map((it) => <Row key={it.number} it={it} press={() => show(it)} ahead={ahead(it)} />)}</Group>}
        {!all.openAt && !all.problem && <ComingRows label="Reading the pull requests" as="prw" icon={16} rows={[["72%", "46%"], ["58%", "52%"], ["80%", "40%"], ["64%", "48%"]]} />}
        {all.openAt > 0 && !open.length && !own && <p className="none">No pull request is open.</p>}
        {all.hasMore && <p className="none" style={{ padding: "10px" }}>GitHub has more. These are the ones that changed last.</p>}
      </div>
    </>
  );
}

const Group = ({ name, children }: { name: string; children: ReactNode }) => <section aria-label={name}><h3 className="mh">{name}</h3>{children}</section>;

/** One that is over, of which only little is known here. */
const Past = ({ it, press, ahead }: { it: PullMark; press: () => void; ahead: Ahead }) => (
  <button type="button" className="row prw" {...ahead} onClick={press}>
    <span style={{ display: "flex", height: 20, alignItems: "center" }}><PullIcon of={it} /></span>
    <span style={{ flex: 1, minWidth: 0 }}>
      <span className="cut" style={{ display: "block", lineHeight: "20px", fontWeight: 500 }}>{spelled(it.title)}</span>
      <span className="cut" style={{ display: "block", fontSize: 12, lineHeight: "17px", color: "var(--dim)" }}>#{it.number}, {lookOf(it.state).name.toLowerCase()}</span>
    </span>
  </button>
);

function Row({ it, press, ahead, isMerging = false }: { it: Servo.OpenPull; press: () => void; ahead: Ahead; isMerging?: boolean }) {
  const tone = toneOf(it.checks);
  const note = [`#${it.number}`, it.author ? spelled(it.author) : null, spelled(it.fork ? `${it.fork}:${it.branch}` : it.branch), it.updated_at ? age(Date.parse(it.updated_at)) : null].filter(Boolean).join("  ");
  const open = it.checks.open ?? [];
  return (
    <button type="button" className="row prw" {...ahead} onClick={press}>
      <span style={{ display: "flex", height: 20, alignItems: "center" }}><PullIcon of={it} isMerging={isMerging} /></span>
      <span style={{ flex: 1, minWidth: 0 }}>
        <span className="cut" style={{ display: "block", lineHeight: "20px", fontWeight: 500 }}>{spelled(it.title)}</span>
        <span className="cut" style={{ display: "block", fontSize: 12, lineHeight: "17px", color: "var(--dim)", whiteSpace: "pre" }}>{note}</span>
      </span>
      {it.comments > 0 && <span className="prn" title={plural(it.comments, "comment")}><Ui of="message-circle" size={13} />{it.comments}</span>}
      {tone && (
        <span className="ck">
          <Stands is={tone} name={checksSay(it.checks)} />
          {it.checks.running > 0 && <span className="ckn">{checkCount(it.checks)}</span>}
          <span className="ckp" aria-hidden="true">
            <b>{checksSay(it.checks)}</b>
            {open.slice(0, 5).map((one, n) => <span key={n} className="ckr"><Stands is={checkTone(one.state)} /><span className="cut" style={{ flex: 1 }}>{spelled(one.name)}</span><span className="sm2">{lasted(one)}</span></span>)}
            {open.length > 5 && <span className="sm2">and {open.length - 5} more</span>}
          </span>
        </span>
      )}
    </button>
  );
}

// One of them

interface Shown {
  at: Conversation;
  all: Repository;
  pull: Servo.Pull;
  me: string | null;
  /** Whether it is the one of the session's branch, which Servo can work on here. */
  isOwn: boolean;
  /** The button that has threads fixed, where the session can do something about them. */
  fix: ((threads: Thread[], name?: string) => ReactNode) | null;
}

function One({ at, place, host, all, own, number, isWide }: { at: Conversation; place: Place; host: Host; all: Repository; own: PullMark | null; number: number; isWide: boolean }) {
  const page = all.page(number);
  const pull = page.pull;
  const { me } = at;
  const view = at.pulls;
  const listed = all.open.find((it) => it.number === number) ?? null;
  const known: PullMark | null = pull?.summary ?? listed ?? (own?.number === number ? own : null);
  const summary = pull?.summary ?? listed;
  const isOwn = own?.number === number;
  const shown: Shown | null = pull && {
    at, all, pull, me, isOwn,
    fix: isOwn && isPending(pull.summary.state) ? (threads, name) => <AskToFix at={at} ask={askAbout(number, threads)} {...(name ? { name } : { isPlain: true })} /> : null,
  };
  const part = shown ? view.part : "overview";
  const isFiles = part === "files";
  return (
    <>
      <div className="lh pbk">
        <button type="button" className="tx" onClick={() => view.show(null)}><Icon of="BACK" />All pull requests</button>
        <span style={{ flex: 1 }} />
        {!isOwn && summary && isPending(summary.state) && <button type="button" className="ch sml lt" onClick={() => void place.newFromPull(at.root, summary)}>Start a session</button>}
        <Again isReading={page.isReading} press={() => all.read(number, true)} />
        {known && <button type="button" className="ib sm" aria-label="Open on GitHub" title="Open on GitHub" onClick={() => host.openLink(known.url)}><Icon of="OUT" /></button>}
        {isOwn && known && isPending(known.state) && <PullButton key={number} at={at} pull={known} />}
      </div>
      <Stale problem={page.problem} readAt={page.readAt} again={() => all.read(number, true)} />
      <div key={part} className={`scroll prd ${isFiles ? "slim" : ""}`}>
        {known && <Head known={known} summary={summary} pull={pull} me={me} isMerging={!!at.mergeOf(number)?.on} />}
        {shown && <Parts {...shown} part={part} />}
        {shown && part === "overview" && <Overview {...shown} />}
        {shown && part === "artifacts" && <Artifacts {...shown} />}
        {shown && part === "comments" && <Comments {...shown} />}
        {shown && part === "commits" && <Commits {...shown} />}
        {shown && part === "checks" && <Checks {...shown} />}
        {!pull && page.isReading && !page.problem && <ComingPull hasHead={!!known} />}
      </div>
      {shown && isFiles && <PullFiles {...shown} isWide={isWide} />}
    </>
  );
}

function Head({ known, summary, pull, me, isMerging }: { known: PullMark; summary: Servo.OpenPull | null; pull: Servo.Pull | null; me: string | null; isMerging: boolean }) {
  const { icon, color, name } = lookOf(known.state, isMerging);
  const who = summary?.author ? named(summary.author, me) : null;
  const commits = pull ? plural(pull.commits.length + pull.left_out.commits, "commit") : null;
  const wants = known.state === "merged" ? "merged" : known.state === "closed" ? "wanted to merge" : who === "you" ? "want to merge" : "wants to merge";
  const by = known.state === "merged" ? (pull?.merged_by ? named(pull.merged_by, me) : null) : who;
  return (
    <header>
      <h2 className="prt">{spelled(known.title)} <span style={{ color: "var(--dim)", fontWeight: 400 }}>#{known.number}</span></h2>
      <div className="prm">
        <span className="pst" style={{ "--c": color } as React.CSSProperties}><Ui of={icon} size={14} />{name.split(",")[0]}</span>
        {summary && (
          <span className="pmw">
            <b>{by === "you" ? "You" : (by ?? "Somebody")}</b> {wants} {commits ?? "its commits"} into <code className="brn">{spelled(summary.base)}</code> from <code className="brn">{spelled(summary.fork ? `${summary.fork}:${summary.branch}` : summary.branch)}</code>
          </span>
        )}
      </div>
    </header>
  );
}

/** So much at the end of the row fades out where it is narrow, in points. */
const FADES = 26;

function Parts({ at, pull, part }: Shown & { part: Part }) {
  const row = useRef<HTMLDivElement>(null);
  // The row moves only where the chosen tab or the one beside it is not all in view, and no further than that takes, so that a click
  // reaches the next one. `scrollIntoView` would move the whole panel too.
  useLayoutEffect(() => {
    const all = row.current!;
    const own = all.querySelector(".on")!;
    const box = all.getBoundingClientRect();
    const left = (own.previousElementSibling ?? own).getBoundingClientRect().left - box.left;
    const right = (own.nextElementSibling ?? own).getBoundingClientRect().right - box.right + FADES;
    if (left < 0) all.scrollLeft += left;
    else if (right > 0) all.scrollLeft += Math.min(right, left);
  }, [part]);
  const { summary, left_out: more } = pull;
  const tone = toneOf(summary.checks);
  const talked = pull.comments.length + more.comments + pull.reviews.filter((it) => it.text.text.trim()).length;
  const parts: [Part, string, Parameters<typeof Ui>[0]["of"], string | number][] = [
    ["overview", "Overview", "git-pull-request", ""],
    ["files", "Files changed", "file-diff", pull.files.length + more.files],
    ["artifacts", "Artifacts", "package", pull.artifacts?.length ?? 0],
    ["comments", "Comments", "message-circle", talked],
    ["checks", "Checks", "list-checks", tone ? checkCount(summary.checks) : 0],
    ["commits", "Commits", "git-commit-horizontal", pull.commits.length + more.commits],
  ];
  return (
    <div ref={row} className="ptabs" role="group" aria-label="Parts of the pull request">
      {parts.map(([id, name, icon, count]) => (
        <button key={id} type="button" className={`ptab ${part === id ? "on" : ""}`} aria-pressed={part === id} onClick={() => at.pulls.toPart(id)}>
          <Ui of={icon} size={14} /><span className="ptn" data-name={name}>{name}</span>{count !== "" && <span className="cnt">{typeof count === "number" ? count.toLocaleString() : count}</span>}
          {id === "checks" && tone === "bad" && <span className="mk1" role="img" aria-label="One failed"><Icon of="CROSS" /></span>}
        </button>
      ))}
    </div>
  );
}

/** What GitHub has beyond the answer. */
function LeftOut({ n, of, url }: { n: number; of: string; url: string }) {
  const open = useContext(OpenLink);
  return n > 0 ? <button type="button" className="tx" style={{ justifySelf: "start" }} onClick={() => open(url)}>{plural(n, of)} more on GitHub<Icon of="OUT" /></button> : null;
}

function Overview(it: Shown) {
  const { all, pull, me } = it;
  const { summary } = pull;
  const open = useContext(OpenLink);
  const people = peopleOf(pull);
  return (
    <div className="prg">
      <aside className="pside" aria-label="Details">
        <Reviewers all={all} pull={pull} me={me} people={people} />
        <Labels all={all} pull={pull} />
        {pull.closes.length > 0 && (
          <section>
            <h3>Closes</h3>
            <div>{pull.closes.map((one) => <button key={one.url} type="button" className="iss lnk" onClick={() => open(one.url)}>#{one.number} {spelled(one.title)}</button>)}</div>
          </section>
        )}
      </aside>
      <div className="ptalk">
        <Description all={all} pull={pull} head={<><Face who={summary.author} /><span className="cut" style={{ flex: 1 }}><b>{nameOf(summary.author, me)}</b> opened this <When at={pull.created_at} /></span></>} />
        {isPending(summary.state) && <Merging {...it} />}
        <Activity {...it} />
      </div>
    </div>
  );
}

/** What a merge still needs, and whether Servo looks after it. */
function Merging({ at, pull, me, isOwn, fix }: Shown) {
  const { number } = pull.summary;
  const act = (gate: Gate) => {
    if (gate.tone === "ok") return null;
    if (gate.id === "checks") {
      const failed = pull.checks.filter((it) => it.state === "failed");
      return failed.length > 0 && fix ? <AskToFix at={at} ask={askToMend(number, failed)} />
      : <button type="button" className="tx" onClick={() => at.pulls.toPart("checks")}>Show</button>;
    }
    if (gate.id === "review" && gate.tone === "bad") return <button type="button" className="tx" onClick={() => at.pulls.toPart("comments")}>Show</button>;
    return gate.id === "state" && pull.conflicts && gate.tone === "bad" && fix
      ? <AskToFix at={at} ask={{ pull: number, all: [{ is: "conflicts", base: pull.summary.base }] }} /> : null;
  };
  return (
    <section className="pcard mbox" aria-label="Ready to merge?">
      {gatesOf(pull, me).map((gate) => (
        <div key={gate.title} className="gate"><Stands is={gate.tone} /><span style={{ flex: 1, minWidth: 0 }}><b>{gate.title}</b><span className="gs">{gate.text}</span></span>{act(gate)}</div>
      ))}
      {isOwn && at.merge && <MergeRow at={at} number={number} isDraft={pull.summary.state === "draft"} />}
    </section>
  );
}

/** The request about checks that failed. */
const askToMend = (pull: number, failed: Servo.PullCheck[]): Request => ({
  pull, all: failed.map((it) => ({ is: "check", name: it.name, ...(lasted(it) ? { took: lasted(it) } : {}) })),
});

function Activity(it: Shown) {
  const { at, pull } = it;
  const { isNewestFirst } = at.pulls;
  const all = useMemo(() => activityOf(pull), [pull]);
  const shown = isNewestFirst ? [...all].reverse() : all;
  return (
    <section aria-label="Activity">
      <div className="pah">
        <h3 className="ph">Activity</h3>
        <button type="button" className="tx" title="Turn the order around" onClick={() => at.pulls.turnAround()}>
          <Ui of={isNewestFirst ? "arrow-down-wide-narrow" : "arrow-up-narrow-wide"} size={14} />{isNewestFirst ? "Newest first" : "Oldest first"}
        </button>
      </div>
      <div className="tline">{shown.map((one) => <Event key={one.id} it={one} {...it} />)}</div>
    </section>
  );
}

const SAID: Record<string, [says: string, icon: Parameters<typeof Ui>[0]["of"], tone: string]> = {
  approved: ["approved", "circle-check", "yes"], changes_requested: ["asked for changes", "file-diff", "nope"],
};

const checkOf = ({ checks }: Servo.PullCommit) => (checks ? <Stands is={checkTone(checks)} /> : null);
const titleOf = (it: Servo.PullCommit) => spelled(it.message.text.split("\n")[0]!);

function Event({ it, at, me }: Shown & { it: Happened }) {
  const who = <b>{nameOf(it.who, me)}</b>;
  if (it.is === "review" || it.is === "comment") {
    const threads = it.is === "review" ? it.threads : [];
    const [says, icon, tone] = (it.is === "review" && SAID[it.state]) || ["commented", "message-circle", ""];
    const n = threads.length + (it.text.trim() ? 1 : 0);
    return (
      <div className="tev">
        <span className={`tic ${tone}`}><Ui of={icon} size={13} /></span>
        <span className="tl3 cut" style={{ flex: 1 }}>{who} {says} <When at={it.at} /></span>
        {n > 0 && <button type="button" className="tx" onClick={() => at.pulls.toPart("comments")}>{plural(n, "comment")}</button>}
      </div>
    );
  }
  if (it.is === "commits") {
    const [first] = it.commits;
    if (it.commits.length === 1)
      return (
        <div className="tev">
          <span className="tic"><Ui of="git-commit-horizontal" size={13} /></span>
          <span className="cut tl3" style={{ flex: 1 }}>{who} <span style={{ color: "var(--dim)" }}>pushed</span> {titleOf(first!)} <When at={it.at} /></span>
          {checkOf(first!)}<code className="sha">{first!.id.slice(0, 7)}</code>
        </div>
      );
    const isUnrolled = at.pulls.rolls.has(it.id);
    const last = it.commits.at(-1)!;
    return (
      <div className="tev tro">
        <span className="tic"><Ui of="git-commit-horizontal" size={13} /></span>
        <div style={{ flex: 1, minWidth: 0 }}>
          <button type="button" className="rol" aria-expanded={isUnrolled} onClick={() => at.pulls.roll(it.id)}>
            <span className="cut">{who} pushed {plural(it.commits.length, "commit")} <When at={it.at} /></span>
            <span className={`chev ${isUnrolled ? "on" : ""}`} style={{ color: "var(--dim)" }}><Icon of="CHEV" /></span><span style={{ flex: 1 }} />{checkOf(last)}
          </button>
          {isUnrolled && <div className="rolb">{it.commits.map((one) => <div key={one.id} className="rolr"><span className="cut" style={{ flex: 1 }}>{titleOf(one)}</span>{checkOf(one)}<code className="sha">{one.id.slice(0, 7)}</code></div>)}</div>}
        </div>
      </div>
    );
  }
  const [says, icon, tone] = it.is === "opened" ? (["opened this", "git-pull-request", ""] as const) : it.is === "merged" ? (["merged this", "git-merge", "yes"] as const) : (["closed this", "git-pull-request-closed", "nope"] as const);
  return (
    <div className="tev">
      <span className={`tic ${tone}`}><Ui of={icon} size={13} /></span>
      <span className="tl3">{who} {says} {it.at !== Infinity && <When at={it.at} />}</span>
    </div>
  );
}

/** What people wrote: the reviews with their comments on the code, and the rest. Those to be dealt with come first. */
function Comments({ at, pull, me, fix }: Shown) {
  const { url } = pull.summary;
  const { left_out: more } = pull;
  const said = useMemo(() => activityOf(pull).filter((it) => it.is === "comment" || (it.is === "review" && (it.text.trim() || it.threads.length))).reverse(), [pull]);
  const [showsDone, setDone] = useState(false);
  const all = threadsOf(pull);
  const open = all.filter(isOpen);
  const done = all.filter((it) => !isOpen(it));
  const card = (one: Thread) => (
    <ThreadCard
      key={one.id} thread={one} me={me} url={url} fix={fix?.([one])}
      go={pull.files.some((file) => file.path === one.place.path) ? () => at.pulls.toPart("files", one.place.path) : undefined}
    />
  );
  if (!said.length) return <p className="none">Nobody has written anything yet.</p>;
  return (
    <>
      <div className="pah cmh">
        <h3 className="ph">{open.length ? `${plural(open.length, "open comment")}` : all.length ? "All comments are resolved" : plural(said.length, "comment")}</h3>
        {fix && open.length > 1 && fix(open, open.length === 2 ? "Ask to fix both" : `Ask to fix all ${open.length}`)}
      </div>
      {said.map((it) => {
        if (it.is !== "review" && it.is !== "comment") return null;
        const threads = it.is === "review" ? it.threads.filter(isOpen) : [];
        const [says, icon, tone] = (it.is === "review" && SAID[it.state]) || ["commented", null, ""];
        if (!it.text.trim() && !threads.length) return null;
        return (
          <article key={it.id} className="pcard rev">
            <header className="rvh">
              <Face who={it.who} /><span className="cut" style={{ flex: 1 }}><b>{nameOf(it.who, me)}</b> {says} <When at={it.at} /></span>
              {icon && <span className={`tic2 ${tone}`}><Ui of={icon} size={14} /></span>}
            </header>
            <Said text={it.text} isCut={it.isCut} url={url} />
            {threads.map(card)}
          </article>
        );
      })}
      {done.length > 0 && (
        <section aria-label="Resolved">
          <button type="button" className="rol" aria-expanded={showsDone} onClick={() => setDone(!showsDone)}>
            <span>{plural(done.length, "resolved comment")}</span><span className={`chev ${showsDone ? "on" : ""}`} style={{ color: "var(--dim)" }}><Icon of="CHEV" /></span>
          </button>
          {showsDone && <article className="pcard rev" style={{ marginTop: 8 }}>{done.map(card)}</article>}
        </section>
      )}
      <LeftOut n={more.comments + more.reviews} of="comment" url={url} />
    </>
  );
}

/** The documents that people, workflows, and agents attached to it. */
function Artifacts({ pull, me }: Shown) {
  const open = useContext(OpenLink);
  const all = pull.artifacts ?? [];
  const [chosen, choose] = useState(all[0]?.number ?? null);
  const it = all.find((one) => one.number === chosen) ?? all[0];
  const link = `${pull.summary.url}/artifacts`;
  if (!it) return (
    <div className="arn">
      <Ui of="package" size={26} color="var(--dim)" />
      <b>No artifacts yet</b>
      <p>People, workflows, and agents can attach a document that shows what was checked, such as a test report or a diagram.</p>
    </div>
  );
  const isOld = (one: Servo.PullArtifact) => !!one.commit && !!pull.head && !one.commit.startsWith(pull.head) && !pull.head.startsWith(one.commit);
  const name = spelled(it.name);
  return (
    <div className="arg">
      <div className="arl" role="group" aria-label="Artifacts">
        {all.map((one) => (
          <button key={one.number} type="button" className={`row arr ${one === it ? "on" : ""}`} aria-pressed={one === it} onClick={() => choose(one.number)}>
            <span className="ari"><Ui of={one.page ? "globe" : "file"} size={15} /></span>
            <span style={{ flex: 1, minWidth: 0 }}>
              <span className="cut" style={{ display: "block", lineHeight: "20px", fontWeight: 500 }}>{spelled(one.name)}</span>
              <span className="cut sm2" style={{ display: "block", lineHeight: "17px" }}>{isOld(one) ? "From an earlier commit" : `${nameOf(one.author, me)}${one.at ? `, ${age(Date.parse(one.at))}` : ""}`}</span>
            </span>
          </button>
        ))}
      </div>
      <article className="pcard rev ard">
        <header className="rvh">
          <Face who={it.author} /><span className="cut" style={{ flex: 1 }}><b>{nameOf(it.author, me)}</b> attached this{it.commit && <> for <code className="sha">{it.commit.slice(0, 7)}</code></>} <When at={it.at} /></span>
          <button type="button" className="ib sm" aria-label="Open on GitHub" title="Open on GitHub" onClick={() => open(link)}><Icon of="OUT" /></button>
        </header>
        {isOld(it) && <div className="stale aro" role="status"><Ui of="triangle-alert" size={15} color="var(--need)" /><span style={{ flex: 1 }}>This is about an earlier commit. The code has changed since.</span></div>}
        {it.page ? (
          <div className="arn">
            <Ui of="globe" size={26} color="var(--dim)" />
            <b>{name} is a web page</b>
            <p>Servo runs no pages from a pull request, since anybody can attach one. GitHub shows it safely.</p>
            <button type="button" className="ch" onClick={() => open(link)}>Open on GitHub</button>
          </div>
        ) : <Said text={it.text.text} isCut={!!it.text.cut} url={link} />}
      </article>
    </div>
  );
}

function Commits({ pull, me }: Shown) {
  const { commits, left_out: more, summary } = pull;
  return (
    <>
      <div className="pcard plist">
        {[...commits].reverse().map((it) => (
          <div key={it.id} className="prc">
            <Face who={it.author} />
            <span style={{ flex: 1, minWidth: 0 }} title={spelled(it.message.text)}>
              <span className="cut" style={{ display: "block", fontWeight: 500 }}>{titleOf(it)}</span>
              <span className="sm2">{nameOf(it.author, me)}{it.at ? `, ${age(Date.parse(it.at))}` : ""}</span>
            </span>
            {checkOf(it)}<code className="sha">{it.id.slice(0, 7)}</code>
          </div>
        ))}
      </div>
      <LeftOut n={more.commits} of="commit" url={`${summary.url}/commits`} />
    </>
  );
}

function Checks({ at, all, pull, fix }: Shown) {
  const open = useContext(OpenLink);
  const { checks, left_out: more, summary } = pull;
  const [opened, setOpened] = useState<string | null>(null);
  const groups = ([["Failed", "bad"], ["Running", "live"], ["Passed", "ok"], ["Other", "wait"]] as const).map(([name, tone]) => ({ name, rows: checks.filter((it) => checkTone(it.state) === tone) })).filter((it) => it.rows.length);
  if (!groups.length) return <p className="none">{countOf(summary.checks).all ? "GitHub did not name them." : "Nothing checks this pull request."}</p>;
  return (
    <>
      {groups.map(({ name, rows }) => (
        <section key={name} aria-label={name}>
          <h3 className="ph prh">{name}</h3>
          <div className="pcard plist">
            {rows.map((it, n) => {
              const url = it.url && /^https:\/\//.test(it.url) ? it.url : null;
              const isFailed = it.state === "failed";
              const job = isFailed ? it.job : null;
              const id = `${it.name} ${it.job ?? n}`;
              const isOpen = opened === id;
              const ask = isFailed && fix ? <AskToFix at={at} ask={askToMend(summary.number, [it])} /> : null;
              const words = <><Stands is={checkTone(it.state)} /><span className="cut" title={spelled(it.name)}>{spelled(it.name)}</span><span className="cut sm2" style={{ flex: 1 }}>{it.state === "running" && lasted(it) ? `for ${lasted(it)}` : lasted(it)}</span></>;
              return (
                <div key={id} className="prcw">
                  <div className="prc">
                    {job != null ? <button type="button" className="pcb" aria-expanded={isOpen} title={isOpen ? "Hide what went wrong" : "Show what went wrong"} onClick={() => setOpened(isOpen ? null : id)}>{words}<span className={`chev ${isOpen ? "on" : ""}`} style={{ color: "var(--dim)" }}><Icon of="CHEV" /></span></button> : words}
                    {!isOpen && ask}
                    {url && <button type="button" className="ib sm" aria-label={`Open ${spelled(it.name)} in the browser`} title={url} onClick={() => open(url)}><Icon of="OUT" /></button>}
                  </div>
                  {job != null && <Grow show={isOpen}><WhyFailed all={all} number={summary.number} check={it} job={job} ask={ask} /></Grow>}
                </div>
              );
            })}
          </div>
        </section>
      ))}
      <LeftOut n={more.checks} of="check" url={`${summary.url}/checks`} />
    </>
  );
}

// Its files

const MARKS: Record<string, Mark> = {
  added: { letter: "A", title: "Added", color: "var(--ok)" }, copied: { letter: "A", title: "Copied", color: "var(--ok)" },
  removed: { letter: "D", title: "Removed", color: "var(--bad)" }, renamed: { letter: "R", title: "Renamed", color: "var(--need)" },
};
const NO_THREADS: Thread[] = [];

/** The files of a pull request, in the same views as those of the project. */
function PullFiles({ at, pull, me, isOwn, fix, isWide }: Shown & { isWide: boolean }) {
  const view = at.pulls;
  const { files, summary, left_out: more } = pull;
  const [hasTree, flipTree] = useTree();
  const [own, side] = useSide();
  const isAbove = side === "above";
  const [hasMenu, setMenu] = useState(false);
  const byPath = useMemo(() => new Map(files.map((it) => [it.path, it])), [files]);
  const nodes = treeOf(byPath.keys(), view.shut);
  const file = view.fileOf(pull);
  const diff = file && view.diffOf(file);
  const markOf = (node: Node) => {
    if (node.kind === "folder") return node.isShut ? IN_IT : null;
    const it = byPath.get(node.path)!;
    return { ...(MARKS[it.state] ?? OTHER), counts: it };
  };
  const threads = useMemo(() => threadsOf(pull), [pull]);
  const mine = file ? threads.filter((it) => it.place.path === file.path && isOpen(it)) : NO_THREADS;
  const placed = useMemo(() => {
    const at = new Map<number, Thread[]>();
    const loose: Thread[] = [];
    for (const it of mine) {
      const line = diff && lineOf(diff, it);
      if (line == null) loose.push(it);
      else at.set(line, [...(at.get(line) ?? []), it]);
    }
    return { at, loose };
  }, [threads, diff]);
  const notesOf = (some: Thread[]) => <Notes threads={some} me={me} url={summary.url} fix={fix ? (it) => fix([it]) : undefined} />;
  const notes = new Map([...placed.at].map(([line, some]) => [line, notesOf(some)]));
  const box = useRef<HTMLDivElement>(null);
  const dots = useRef<HTMLButtonElement>(null);
  const [hasRoom, setRoom] = useState(false);
  useEffect(() => {
    const eye = new ResizeObserver(([it]) => setRoom(it!.contentRect.width >= TWO));
    eye.observe(box.current!);
    return () => eye.disconnect();
  }, []);
  const { picked } = view;
  const excerpt = diff && picked && file ? excerptOf(diff, picked, file.path) : null;
  return (
    <>
      <div ref={own} className={`lh ${side === "right" ? "trE" : ""}`} style={{ position: "relative" }}>
        <button
          type="button" className={`ib sm ${hasTree ? "on" : ""}`} aria-label="File tree" title={hasTree ? "Hide the file tree" : "Show the file tree"} aria-pressed={hasTree} onClick={flipTree}
        ><Icon of="TREE" /></button>
        <span className="lhs"><span>{filesOf(files.length + more.files)}</span><Counts of={pull} /></span>
        <span style={{ flex: 1 }} />
        <LeftOut n={more.files} of="file" url={`${summary.url}/files`} />
        {isOwn && isPending(summary.state) && (
          <button type="button" className="tx" onClick={() => {
            at.changes.look({ kind: "branch" });
            at.showPanel(true, "Changes");
          }}>Comment in Changes</button>
        )}
        <button ref={dots} type="button" className={`ib sm ${hasMenu ? "on" : ""}`} aria-label="More" title="More" aria-expanded={hasMenu} disabled={!diff} onClick={() => setMenu(!hasMenu)}><Icon of="MORE" /></button>
        {hasMenu && <More close={() => setMenu(false)} find={() => at.inFile.open()} button={() => dots.current} />}
      </div>
      <div style={layAt(side)}>
        {hasTree && <Tree isAbove={isAbove} nodes={nodes} chosen={file?.path ?? null} attach={() => null} edit={() => null} choose={(path) => view.choose(path)} fold={(folder) => view.fold(folder)} markOf={markOf} />}
        <div ref={box} className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column" }}>
          {file && (
            <div className="fhead">
              <span className="cut" title={file.from ? `${file.path}, before ${file.from}` : file.path}><bdi>{spelled(hasTree ? file.path.split("/").at(-1)! : file.path)}</bdi></span>
              <Counts of={file} />
              {mine.length > 0 && <span className="sm2">{plural(mine.length, "open comment")}</span>}
            </div>
          )}
          {placed.loose.length > 0 && <div className="scroll loose" aria-label="Comments whose lines are gone">{notesOf(placed.loose)}</div>}
          {diff && <FindInText find={at.inFile} />}
          {file && diff ? (
            <Lines
              key={file.path} find={at.inFile} diff={diff} columns={isWide && hasRoom && diff.hasBoth ? 2 : 1} label={`The lines of ${file.path}`} notes={notes}
              picked={picked} pick={(it) => view.pick(it)}
            >
              {picked && (
                <PickedBar
                  key={`${picked.a}`} at={at} canAttach={!!excerpt} of={excerpt} clear={() => view.pick(null)}
                  attach={(note) => {
                    if (!excerpt) return;
                    const { path, first, last, text } = excerpt.excerpt;
                    at.attachRemark({ pull: summary.number, path, first, last, code: text }, note);
                  }}
                />
              )}
            </Lines>
          ) : (
            <div className="paper" style={{ flex: 1, minHeight: 0, display: "flex" }}>
              <p className="none" style={{ padding: 20 }}>{!file ? "It changes no file." : file.state === "renamed" && !file.added && !file.removed ? `Only its name is another. It was ${spelled(file.from ?? "")}.` : "GitHub has no lines for this file. It is large, or not a text."}</p>
            </div>
          )}
          {file?.patch?.cut && <p className="sm2" style={{ margin: "0 8px" }}>The rest of this file is on GitHub.</p>}
        </div>
      </div>
    </>
  );
}
