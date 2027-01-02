import type * as Servo from "servo-protocol";
import { type ReactNode, memo, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { type Attached, FROM_GITHUB, type Remark, isTerminal } from "../model/attach";
import type { Shown } from "../model/changes";
import type { Conversation } from "../model/conversation";
import { type Edited, editOf } from "../model/command-edits";
import { beganBy, leadOf, skillsSaid } from "../model/began";
import { type Remedy, remedyName } from "../model/failed";
import { type Mention, type Said, saidIn } from "../model/mention";
import { sentRefs } from "../model/refs";
import { type Pictures, urlOf } from "../model/pictures";
import { isOfPage, readBeside, split, tagsIn } from "../model/browser/marks";
import { type Row, kindOf, opens, tookOf, typedIn } from "../model/rows";
import { endedAs, printed, sandboxed } from "../model/said";
import { output, spelled } from "../model/seen";
import { clock, ended, hourOf, type Kind, took, whenFully } from "../model/words";
import { BeganCard } from "./Began";
import { TaskCard } from "./TaskCard";
import { Picture, Shots, StoredPicture } from "./Attached";
import { FullOutputDialog } from "./FullOutputDialog";
import { FixCard } from "./FixCard";
import { CanvasCard } from "./Canvas";
import { McpViewCard } from "./McpView";
import { PlanNote } from "./PlanCard";
import { FlowNote } from "./FlowRun";
import { PullOffer } from "./PullOffer";
import { ShownPictures } from "./Shown";
import { noteIcon } from "../model/commands";
import { Icon, Line, Ui, WorkIcon } from "./icons";
import { Counts } from "./Changes";
import { Lines } from "./Lines";
import { filesOf } from "../model/undo";
import { SaidText } from "./Mention";
import { Grow, Pane, useCopy, useSought } from "./Parts";
import { Rich } from "./Rich";
import { Coded, Told } from "./Told";

type Blocked = Extract<Row, { kind: "block" }>;
type Folded = Extract<Row, { kind: "fold" }>;

/** A row, with the rows that stand in it when it is open. */
export type Whole = { row: Folded; inside: Blocked[] } | { row: Blocked };

export function wholes(rows: Row[]): Whole[] {
  const all: Whole[] = [];
  let fold: Blocked[] | null = null;
  for (const row of rows) {
    if (row.kind === "fold") all.push({ row, inside: (fold = []) });
    else if (row.isInside && fold) fold.push(row);
    else {
      fold = null;
      all.push({ row });
    }
  }
  return all;
}

export const Clock = ({ since }: { since: string | null | undefined }) => {
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, []);
  const from = since ? Date.parse(since) : NaN;
  return Number.isNaN(from) ? null : <span className="t">{clock((Date.now() - from) / 1000)}</span>;
};

const Arrow = ({ isOn = false }) => <span className={`chev ${isOn ? "on" : ""}`}><Icon of="CHEV" /></span>;

const LineCounts = ({ of }: { of: Servo.LineCounts }) => (of.added || of.removed ? <span className="lnc"><Counts of={of} /></span> : null);

/**
 * One line for finished work: each kind of it with its icon, the command itself, and how long it took. The arrow stands after the
 * words, or, in one of the lines inside of another, in place of the icon.
 */
function Work({ parts, command, lines, time, isOpen, isInside = false, isBad, press }: {
  parts: { kind: Kind | null; text: string; lines?: Servo.LineCounts | undefined }[]; command?: ReactNode; lines?: Servo.LineCounts | null; time: number | null; isOpen: boolean | null; isInside?: boolean; isBad?: boolean; press: () => void;
}) {
  const can = isOpen !== null;
  const after = can && !isInside && <Arrow isOn={isOpen} />;
  const inside = (
    <>
      <span className="wks">
        {parts.map(({ kind, text, lines }, at) => (
          <span key={at} className="wp">
            <span className="sig">{kind && <WorkIcon kind={kind} />}{can && isInside && <Arrow isOn={isOpen} />}</span>
            <span className={`wk ${command ? "cut" : ""}`}>{text}{lines && <LineCounts of={lines} />}{at === parts.length - 1 && !command && after}</span>
          </span>
        ))}
      </span>
      {command && <>{typeof command === "string" ? <code className="cmd cut">{command}</code> : command}{lines && <LineCounts of={lines} />}{after}</>}
      {time !== null && <span className="t">{took(time)}</span>}
    </>
  );
  const look = `fold ${isInside ? "in1" : ""} ${isBad ? "bad" : ""}`;
  return can ? <button type="button" className={look} aria-expanded={isOpen} onClick={press}>{inside}</button> : <div className={look}>{inside}</div>;
}

export const nameOf = (it: Servo.Block): string =>
  it.kind === "thought" ? (it.took_ms != null ? `Thought for ${took(it.took_ms)}` : "Thought")
  : (it.kind === "command" || it.kind === "shell") && it.description ? spelled(it.description)
  : it.kind === "outside" && it.from === LAST_RUN ? spelled(it.text).replace(`From ${LAST_RUN}`, "Its last run said")
  : spelled(it.text);
/** Who the answer of an automation's last run is from, in what Servo writes down. */
const LAST_RUN = "last-run";
export const isBad = (it: Servo.Block) =>
  (it.kind === "command" || it.kind === "shell") && (it.ran === "failed" || it.ran === "refused");

/** The pictures that it took. */
const Taken = ({ block, at }: { block: Servo.Block; at: Conversation }) =>
  block.kind === "command" && block.pictures?.length ? <Shots files={block.pictures} name={nameOf(block)} pictures={at.pictures} /> : null;

/** What a block has more to show of. */
function Inside({ block, level, at }: { block: Servo.Block; level: Servo.CommandLevel; at: Conversation }): ReactNode {
  switch (block.kind) {
    case "thought": return <Thought text={block.markdown} isLive={block.state === "live"} />;
    case "agent":
    case "outside": if (block.kind === "outside" && isRemark(block)) return <Remarks text={block.message} />;
      return <Rich text={block.kind === "agent" ? block.markdown : block.message} />;
    case "hook": return <div className="out">{spelled(output(block.message))}</div>;
    case "command":
    case "shell": {
      const paper = <div className="out"><b>$ {spelled(block.command)}</b><Printed it={block} at={at} hasEnd /></div>;
      return level === "output"
        ? <div style={{ position: "relative" }}><Pane most={240} followsEnd>{paper}</Pane></div> : paper;
    }
    default: return null;
  }
}

const Thought = ({ text, isLive }: { text: string; isLive: boolean }) => (
  <div className="thw">
    <Pane most={240} followsEnd={isLive}>
      <div>{text.trim().split(/\n\s*\n/).map((it, at) => <p key={at}>{spelled(it.replace(/^\*\*(.+)\*\*$/, "$1"))}</p>)}</div>
    </Pane>
  </div>
);

/** What a command printed, with a way to all of it where the middle was left out. */
function Printed({ it, at, hasEnd = false, text = printed(it) }: { it: Servo.CommandBlock; at: Conversation; hasEnd?: boolean; text?: { start: string; end: string } }) {
  const { start, end } = text;
  const last = hasEnd ? endedAs(it) : (it.problem?.message ?? "");
  const isCut = !!it.output?.more || !!start;
  return (
    <>
      {start && <span>{spelled(start)}</span>}
      {isCut && <LeftOut it={it} at={at} shown={start} />}
      {end && <span>{spelled(end)}</span>}
      {last && <span>{spelled(last)}</span>}
    </>
  );
}

function LeftOut({ it, at, shown }: { it: Servo.CommandBlock; at: Conversation; shown: string }) {
  const [isOpen, setOpen] = useState(false);
  const saved = it.output?.saved;
  const lines = it.output?.lines;
  if (saved == null) return <span aria-label="Some lines are left out">⋯</span>;
  return (
    <>
      <button type="button" className="lout" onClick={() => setOpen(true)}>
        <span>{lines ? `Show all ${lines.toLocaleString("en-US")} lines` : "Show all of it"}</span>
      </button>
      {isOpen && <AllOf it={it} at={at} saved={saved} skipped={shown ? shown.split("\n").length : 0} close={() => setOpen(false)} />}
    </>
  );
}

function AllOf({ it, at, saved, skipped, close }: { it: Servo.CommandBlock; at: Conversation; saved: number; skipped: number; close: () => void }) {
  const from = useMemo(() => at.outputOf(saved), [at, saved]);
  const win = document.querySelector(".win");
  const facts = [failedAs(it), it.took_ms != null ? took(it.took_ms) : null].filter((one) => one !== null);
  // A dot would end the title.
  const title = spelled(it.description || it.command.split("\n")[0]!).replace(/ · /g, ", ");
  return win && createPortal(<FullOutputDialog title={title} facts={facts} from={from} skipped={skipped} close={close} />, win);
}

const failedAs = (it: Servo.CommandBlock) =>
  it.timed_out ? "Took too long" : it.signal ? `Signal ${it.signal}` : it.exit_code ? `Exit code ${it.exit_code}`
  : it.ran === "failed" || it.ran === "refused" ? "Failed" : null;

const firstLine = (it: Servo.Block) =>
  it.kind === "command" || it.kind === "shell" ? spelled(it.command.trim().split("\n")[0]!) : null;

const iconOf = (it: Servo.ChangedFile): Kind => (it.status === "added" ? "new" : it.status === "deleted" ? "gone" : "edit");
const shortOf = (path: string) => spelled(path.split("/").at(-1)!);

/** The lines of a file that a command changed, once they are read. */
function FileLines({ set, file, at, isOpen }: { set: Edited; file: Servo.ChangedFile; at: Conversation; isOpen: boolean }) {
  const [shown, setShown] = useState<Shown | null>(null);
  useEffect(() => {
    if (!isOpen || shown?.is === "lines") return;
    let isHere = true;
    void at.commandEdits.linesOf(set, file).then((it) => isHere && setShown(it));
    return () => {
      isHere = false;
    };
  }, [isOpen, set, file]);
  return (
    <Grow show={isOpen && !!shown}>
      <div className="dfb">
        {shown?.is === "lines" ? <Lines diff={shown.diff} columns={1} most={420} label={`What changed in ${spelled(file.path)}`} />
        : shown && <p>{shown.is === "words" ? shown.text : spelled(shown.problem.message)}</p>}
      </div>
    </Grow>
  );
}

/** A way from a file's row to the side panel, with all that the session changed. */
const ToChanges = ({ file, at }: { file: Servo.ChangedFile; at: Conversation }) => {
  const name = `Open ${shortOf(file.path)} in Changes`;
  return <button type="button" className="ib sm tch" aria-label={name} title={name} onClick={() => at.showChanged(file.path)}><Ui of="arrow-up-right" size={14} /></button>;
};

/** One file of several that a command changed. */
function FileRow({ set, file, at }: { set: Edited; file: Servo.ChangedFile; at: Conversation }) {
  const [isOpen, setOpen] = useState(false);
  return (
    <div className="step">
      <div className="fr">
        <Work parts={[{ kind: iconOf(file), text: spelled(file.path), lines: file.counts ?? undefined }]} time={null} isOpen={isOpen} isInside press={() => setOpen(!isOpen)} />
        <ToChanges file={file} at={at} />
      </div>
      <FileLines set={set} file={file} at={at} isOpen={isOpen} />
    </div>
  );
}

/** What was run to change files, and what it printed. The files say more, so it is closed. */
function Run({ block, level, at }: { block: Servo.Block; level: Servo.CommandLevel; at: Conversation }) {
  const [isOpen, setOpen] = useState(level === "output");
  return (
    <div className="step">
      <Work parts={[{ kind: "command", text: "Command" }]} command={isOpen ? null : firstLine(block)} time={null} isOpen={isOpen} isInside press={() => setOpen(!isOpen)} />
      <Grow show={isOpen}><div className="sin"><Inside block={block} level={level} at={at} /></div></Grow>
    </div>
  );
}

/** A command that changed files. It opens to their lines. */
function EditRow({ row, block, set, at }: { row: Blocked; block: Servo.Block; set: Edited; at: Conversation }) {
  const edit = editOf([set])!;
  const one = set.files.length === 1 ? set.files[0]! : null;
  const level = at.transcript.detail.commands;
  return (
    <div data-b={block.order} className="step">
      <div className="fr">
        <Work
          parts={[{ kind: one ? iconOf(one) : "files", text: nameOf(block) }]} time={tookOf(block)} lines={edit.counts}
          command={one ? shortOf(one.path) : <span className="cmd cut txt">{filesOf(edit.files)}</span>}
          isOpen={row.isOpen} isInside={row.isInside} isBad={row.isInside && isBad(block)} press={() => at.transcript.toggle(row.id)}
        />
        {one && <ToChanges file={one} at={at} />}
      </div>
      <Taken block={block} at={at} />
      <Grow show={row.isOpen}>
        {row.isOpen && (
          <div className="sin eds">
            {one ? <FileLines set={set} file={one} at={at} isOpen /> : set.files.map((it) => <FileRow key={it.path} set={set} file={it} at={at} />)}
            <Run block={block} level={level} at={at} />
          </div>
        )}
      </Grow>
    </div>
  );
}

/** A piece of work on its line, which opens in place under it. */
function StepRow({ row, at, text, isQuiet = false }: {
  row: Blocked; at: Conversation;
  /** In place of its name. */
  text?: string;
  /** Without the command beside what it is for. */
  isQuiet?: boolean;
}) {
  const { block, edited } = row;
  const level = at.transcript.detail.commands;
  const can = opens(block);
  if (edited && block.kind === "command") return <EditRow row={row} block={block} set={edited} at={at} />;
  return (
    <div data-b={block.order} className="step">
      <Work
        parts={[{ kind: kindOf(block) ?? (row.isInside ? null : "agent"), text: text ?? nameOf(block) }]} time={tookOf(block)}
        command={row.isOpen || isQuiet || level === "description" || !hasName(block) ? null : firstLine(block)}
        isOpen={can ? row.isOpen : null} isInside={row.isInside} isBad={row.isInside && isBad(block)} press={() => at.transcript.toggle(row.id)}
      />
      {(row.isInside || !can) && <Taken block={block} at={at} />}
      {can && <Grow show={row.isOpen}><div className="sin">{!row.isInside && <Taken block={block} at={at} />}<Inside block={block} level={level} at={at} /></div></Grow>}
    </div>
  );
}

function FoldRow({ row, inside, at }: { row: Folded; inside: Blocked[]; at: Conversation }) {
  const { fold } = row;
  return (
    <div className="step">
      <Work parts={fold.parts.length ? fold.parts : [{ kind: "command", text: spelled(fold.line) }]} time={fold.tookMs} isOpen={fold.isOpen} press={() => at.transcript.toggle(row.id)} />
      <Grow show={fold.isOpen}>
        <div className="sin kids">{inside.map((it) => <StepRow key={it.id} row={it} at={at} />)}</div>
      </Grow>
    </div>
  );
}

/** Whether its name says more than the command does. */
const hasName = (it: Servo.Block) => (it.kind === "command" || it.kind === "shell") && !!it.description;

/** `children`, which fade into what comes with another `id`. */
function Fades({ id, children }: { id: string; children: ReactNode }) {
  const last = useRef(children);
  const [now, turn] = useState<{ id: string; was: { id: string; it: ReactNode } | null }>({ id, was: null });
  if (now.id !== id) turn({ id, was: { id: now.id, it: last.current } });
  useEffect(() => {
    last.current = children;
  });
  return (
    <span className="fades">
      {now.was && <span key={`was ${now.was.id}`} className="went" aria-hidden onAnimationEnd={() => turn({ id, was: null })}>{now.was.it}</span>}
      <span key={id} className="came">{children}</span>
    </span>
  );
}

/** For how long something has to go on before the line says for how long it does, in milliseconds. */
const SOON = 2000;
function Since({ at }: { at: string | null | undefined }) {
  const from = at ? Date.parse(at) : NaN;
  const [isLate, setLate] = useState(() => Date.now() - from >= SOON);
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), Math.max(0, from + SOON - Date.now()));
    return () => clearTimeout(timer);
  }, [from]);
  return isLate ? <Clock since={at} /> : null;
}

/** What goes on now. The line stays as it is from step to step, and only its words change. */
function Live({ row, at }: { row: Blocked; at: Conversation }) {
  const { block } = row;
  const level = at.transcript.detail.commands;
  const can = opens(block);
  const isThought = block.kind === "thought";
  // What it is for comes a few letters at a time, and after the command.
  const isWritten = block.kind === "command" && block.ran === "writing";
  const name = isThought ? "Thinking" : isWritten ? "Writing a command" : nameOf(block);
  const beside = isThought ? row.line && spelled(row.line) : isWritten || level === "description" || !hasName(block) ? null : firstLine(block);
  const line = (
    <>
      <Icon of="SPIN" />
      <Fades id={isThought ? name : `${block.order} ${name}`}>
        <b className="cut">{name}</b>
        {!row.isOpen && (isThought ? <Fades id={beside ?? ""}>{beside && <span className="cut">{beside}</span>}</Fades> : beside && <code className="cmd cut">{beside}</code>)}
      </Fades>
      {block.state === "live" && <Since key={block.order} at={block.at} />}
    </>
  );
  return (
    <div className="step" data-b={block.order}>
      {/* A thought has nothing to open before its first words, and one button for both keeps the line as it is. */}
      <button type="button" className="now" {...(can ? { "aria-expanded": row.isOpen } : { "aria-disabled": true })} onClick={() => can && at.transcript.toggle(row.id)}>{line}</button>
      <Grow show={row.isOpen && can}><div className="sin"><Inside block={block} level={level} at={at} /></div></Grow>
    </div>
  );
}

/** What the owner said. `sent` is on its way, and `block` is what Servo has of it. */
export function Message({ text: whole, sent = [], block, order, pictures, undo, nameOf, open, at, known }: {
  /** The commands there are, which say where the one comes from that it begins with. */
  known: Servo.SlashState[] | null; at: Conversation;
  text: string; open: (it: Mention) => void; nameOf?: ((tag: string) => string | undefined) | undefined; order?: number; sent?: Attached[]; block?: Servo.UserBlock & { at?: string | null; beside?: ReadonlyMap<string, string> }; pictures?: Pictures; undo?: (() => void) | undefined;
}) {
  const { text: typed, notes } = useMemo(() => split(whole), [whole]);
  const began = beganBy(typed, block?.command);
  const skills = skillsSaid(began ? began.words : typed, known, block?.skills);
  const lead = began || skills[0]?.from === 0 ? null : leadOf(typed, known, block?.skills);
  const text = began ? began.words : typed;
  const files = block?.attachments ?? [];
  const images = files.filter((it) => it.media_type.startsWith("image/"));
  const names: Said[] = [
    ...sentRefs(at, text, saidIn(text, sent, block, pictures), block?.files),
    ...skills,
    ...tagsIn(text).filter((it) => nameOf?.(it.tag)).map((it) => ({ ...it, path: it.tag, isMark: true })),
  ].sort((a, b) => a.from - b.from);
  // The text says the others.
  const rest = files.filter((it) => !images.includes(it) && !names.some((name) => name.mention?.held?.id === it.blob));
  const [isDone, copy] = useCopy(() => whole);
  const beside = (
    <>
      {notes.map((it) => <span key={it.n} className="tagf"><span className="wnum">{it.n}</span><b>{spelled(nameOf?.(it.tag) ?? it.tag)}</b> {spelled(it.note)}</span>)}
      {rest.map((it, n) => <span key={n} className="tagf"><b>{spelled(it.name ?? "File")}</b></span>)}
    </>
  );
  const words = <>{beside}<SaidText text={text} names={names} open={open} lead={lead} /></>;
  return (
    <div className="mew" data-b={order}>
      <span className="mact">
        {block?.at && <time dateTime={block.at} title={whenFully(block.at)}>{hourOf(block.at)}</time>}
        {undo && (
          <button type="button" className="ib sm" data-tip="Undo from here" aria-label="Undo from here" title="Undo from here" onClick={undo}>
            <Icon of="UNDO" />
          </button>
        )}
        <button type="button" className="ib sm" data-tip="Copy" aria-label="Copy the message" onClick={copy}>
          <Icon of={isDone ? "CHECK" : "COPY"} />
        </button>
      </span>
      <div className="mec">
        {sent.filter((it) => it.is === "picture" && it.data).map((it) => <Picture key={it.tag} name={spelled(it.name)} url={urlOf(it)} />)}
        {pictures && images.map((it, n) => <StoredPicture key={n} file={it} pictures={pictures} />)}
        {began ? <BeganCard it={began} at={at} order={order} words={(text || notes.length > 0 || rest.length > 0) && words} /> : <div className="me mkd">{words}</div>}
      </div>
    </div>
  );
}

function End({ it, cost, reply }: { it: Servo.TurnEndBlock & { at?: string | null }; cost: string | null; reply: () => string }) {
  const [isDone, copy] = useCopy(reply);
  const stopped = it.stopped_by;
  // It only shows while the pointer is there, so it leaves no gap before what always does.
  const when = it.at && <time dateTime={it.at} title={whenFully(it.at)}>{cost || stopped ? hourOf(it.at) : ` at ${hourOf(it.at)}`}</time>;
  return (
    <div className="fin">
      <span className="fi">{it.reason === "completed" ? <Icon of="CHECK" /> : it.reason === "error" ? <Icon of="CROSS" /> : <Icon of="STOP" />}</span>
      <span>{ended(it)}{!cost && !stopped && when}{stopped ? `: ${spelled(stopped.reason)}` : ""}</span>
      {cost && <span className="tx" style={{ display: "flex" }}>{cost}</span>}
      {(cost || stopped) && when}
      <button type="button" className="ib sm cpy" data-tip="Copy" aria-label="Copy the reply" onClick={copy}>
        <Icon of={isDone ? "CHECK" : "COPY"} />
      </button>
    </div>
  );
}

const Note = ({ text, hint, order, icon, isWarning = false }: {
  text: string; hint?: string | null | undefined; order?: number; isWarning?: boolean;
  /** How what it is about is drawn. */
  icon?: string | undefined;
}) => (
  <div data-b={order} style={{ display: "flex", gap: 9, fontSize: 13, lineHeight: "20px", color: isWarning ? "var(--ink)" : "var(--dim)" }}>
    {isWarning && <span style={{ display: "flex", height: 20, alignItems: "center" }}><Ui of="triangle-alert" size={15} color="var(--need)" /></span>}
    {icon && <span className="plm"><Line d={icon} size={15} /></span>}
    {isWarning ? <Told text={text} hint={hint} /> : <span style={{ minWidth: 0, overflowWrap: "anywhere" }}><Coded text={text} /></span>}
  </div>
);

/** That the sandbox refused something, in one line that opens to all of it. */
function Refusals({ says, note }: { says: string; note: string }) {
  const own = useRef<HTMLDivElement>(null);
  const [isOpen, setOpen] = useState(false);
  const [isSought, setSought] = useState(false);
  useSought(own, setSought);
  const shows = isOpen || isSought;
  return (
    <div className="shfo" ref={own} data-seek>
      {/* The search counts the words of the note and not these. */}
      <button type="button" className="tx" aria-expanded={shows} onClick={() => setOpen(!shows)}><Ui of="shield" size={14} /><span>{says}</span><Arrow isOn={shows} /></button>
      <Grow show={shows}><p>{spelled(note)}</p></Grow>
    </div>
  );
}

/** A command that the owner ran, with what it printed. */
function Ran({ it, at, order, isLive, since }: { it: Servo.CommandBlock; at: Conversation; order: number; isLive: boolean; since: string | null | undefined }) {
  const said = it.output?.end || it.output?.start || it.output?.binary || it.problem;
  const [isDone, copy] = useCopy(() => output([it.output?.start, it.output?.end].filter(Boolean).join("\n\n…\n\n")));
  const failed = failedAs(it);
  const whole = printed(it);
  const { says, note, rest } = sandboxed(whole.start || whole.end);
  const text = whole.start ? { start: rest, end: whole.end } : { start: "", end: rest };
  const hasText = text.start || text.end || it.output?.more || it.problem;
  return (
    <section className="shl in" aria-label="A command you ran" data-b={order}>
      <header>
        <span style={{ display: "flex", color: "var(--accent)" }}><Ui of="terminal" size={15} /></span>
        <code className="cut" title={spelled(it.command)}>{spelled(it.command)}</code>
        {said && !isLive && (
          <button type="button" className="ib sm cpy" aria-label="Copy the output" title="Copy the output" onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button>
        )}
        {failed && !isLive && <span style={{ color: "var(--bad)" }}>{failed}</span>}
        {isLive ? <><Icon of="SPIN" /><Clock since={since} /></> : it.took_ms != null && <span className="t">{took(it.took_ms)}</span>}
      </header>
      {says && <Refusals says={says} note={note} />}
      {hasText && <div style={{ position: "relative" }}><Pane most={240} isCommand followsEnd label="What it printed"><div className="shp"><Printed it={it} at={at} text={text} /></div></Pane></div>}
    </section>
  );
}

const isRemark = (it: Servo.Block) => it.kind === "outside" && it.from === FROM_GITHUB;

/** What others wrote on GitHub that went beside the owner's message, one line of JSON for each. */
function Remarks({ text }: { text: string }) {
  const all = text.split("\n").flatMap((line) => {
    try {
      return [JSON.parse(line) as Partial<Remark>];
    } catch {
      return [];
    }
  });
  if (!all.every((it) => typeof it.path === "string" && typeof it.code === "string")) return <Rich text={text} />;
  return all.map((it, n) => (
    <div key={n} style={{ marginTop: n ? 10 : 0 }}>
      <span className="sm2">{spelled(`${it.path}, line ${it.last}${it.author ? `, ${it.author} on #${it.pull}` : `, #${it.pull}`}`)}</span>
      {typeof it.text === "string" && <p style={{ margin: "2px 0 0", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{spelled(it.text)}</p>}
    </div>
  ));
}

export const RowView = memo(
  function RowView({ whole, at, known, beside, cost, remedies, next, reply, canUndo }: {
    /** The commands there are, for a message that begins with one. */
    known: Servo.SlashState[] | null;
    /** What a terminal showed that went with this message, by its name there. */
    beside: ReadonlyMap<string, string> | null;
    /** Whether something ran after this message that can have changed files. */
    canUndo: boolean; whole: Whole; at: Conversation; cost: string | null; remedies: Remedy[]; next: Remedy | null; reply: () => string; level: string;
  }): ReactNode {
    if ("inside" in whole) return <FoldRow row={whole.row} inside={whole.inside} at={at} />;
    const { row } = whole;
    const { block } = row;
    const isLive = block.state === "live";
    switch (block.kind) {
      case "user": {
        const request = at.requestOf(block.queue_id, row.order);
        const told = at.toldTo(block);
        if (told) return <TaskCard info={told} block={block} />;
        const undo = canUndo ? () => at.openUndo(block.message) : undefined;
        if (request) return <FixCard request={request} at={at} order={block.order} undo={undo} />;
        return <Message at={at} known={known} text={typedIn(block.message)} open={(it) => at.opens(it)} nameOf={(tag) => at.markedAs(tag, row.order)} block={beside ? { ...block, beside } : block} order={block.order} pictures={at.pictures} undo={undo} />;
      }
      case "reply":
        return (
          <>
            {block.markdown && <Rich text={block.markdown} isLive={isLive} order={block.order} />}
            {block.cut && !isLive && <Note text={block.cut === "interrupted" ? "Stopped here" : `Cut short: ${block.cut}`} />}
          </>
        );
      case "turn_end": return <End it={block} cost={cost} reply={reply} />;
      case "failure":
        return (
          <section className="fail" aria-label="The turn failed" data-b={block.order}>
            <span className="fi"><Icon of="CROSS" /></span>
            <Told isError text={block.text} hint={block.hint} />
            {remedies.length > 0 && (
              <span className="fb">
                {remedies.map((it) => <button key={it} type="button" className={`ch ${it === next ? "go" : "sml"}`} style={it === next ? { height: 30 } : undefined} onClick={() => void at.take(it)}>{remedyName(it)}</button>)}
              </span>
            )}
          </section>
        );
      case "warning": return <Note text={block.text} hint={block.hint} order={block.order} isWarning />;
      case "pictures": return <ShownPictures block={block} pictures={at.pictures} />;
      case "shell": return <Ran it={block} at={at} order={block.order} isLive={isLive} since={block.at} />;
      case "thought":
      case "command":
      case "agent":
      case "hook":
      case "skill":
      case "question":
      case "outside": {
        // What a terminal showed, or a page says about its annotations, which the message before it names already.
        if (block.kind === "outside" && at.isBeside(row.order) && (isTerminal(block.from) || (isOfPage(block.from) && readBeside(block.message)))) return null;
        if (isRemark(block) && at.isOfRequest(row.order)) return null;
        if (row.isNow || (isLive && !(block.kind === "command" && block.ran === "job"))) return <Live row={row} at={at} />;
        return isRemark(block) ? <StepRow row={row} at={at} text="From GitHub, with your message" isQuiet /> : <StepRow row={row} at={at} />;
      }
      case "note":
        if (block.workflow) return <FlowNote at={at} block={block} />;
        if (block.mcp_view) return <McpViewCard at={at} block={block} />;
        if (block.pull) return <PullOffer at={at} block={block} />;
        if (block.canvas) return <CanvasCard at={at} block={block} />;
        if (block.plan) return <PlanNote at={at} block={block} isOpen={opens(block) ? row.isOpen : null} press={() => at.transcript.toggle(row.id)} />;
        return <Note text={block.text} order={block.order} icon={noteIcon(block)} />;
      default: return <Note text={block.text} order={block.order} />;
    }
  },
  (one, other) =>
    one.canUndo === other.canUndo && one.beside?.size === other.beside?.size && one.cost === other.cost && one.level === other.level && one.at === other.at && one.known === other.known &&
    one.remedies.join() === other.remedies.join() && one.next === other.next && one.whole.row === other.whole.row &&
    ("inside" in one.whole ? one.whole.inside : []).every((it, n) => it === ("inside" in other.whole ? other.whole.inside[n] : null)) &&
    ("inside" in one.whole ? one.whole.inside.length : 0) === ("inside" in other.whole ? other.whole.inside.length : 0),
);
