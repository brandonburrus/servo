import type * as Servo from "servo-protocol";
import { Fragment, type ReactNode, memo, useEffect, useRef, useState, useMemo } from "react";
import type { Attached } from "../model/attach";
import type { Conversation } from "../model/conversation";
import { type Remedy, remedyName } from "../model/failed";
import { namesOf } from "../model/names";
import { type Pictures, urlOf } from "../model/pictures";
import { FROM, readBeside, split, tagsIn } from "../model/browser/marks";
import { type Row, kindOf, opens, tookOf, typedIn } from "../model/rows";
import { output, spelled } from "../model/seen";
import { type Part, clock, ended, took } from "../model/words";
import { Picture, StoredPicture } from "./Attached";
import { Icon, Ui, WorkIcon } from "./icons";
import { Grow, Pane, useCopy } from "./Parts";
import { Rich } from "./Rich";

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

const Clock = ({ since }: { since: string | null | undefined }) => {
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, []);
  const from = since ? Date.parse(since) : NaN;
  return Number.isNaN(from) ? null : <span className="t">{clock((Date.now() - from) / 1000)}</span>;
};

/** One line that stands for finished work. */
function Work({ parts, time, isOpen, isBad, press }: {
  parts: Part[]; time: number | null; isOpen: boolean | null; isBad?: boolean; press: () => void;
}) {
  const inside = (
    <>
      {isOpen !== null && <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span>}
      <span className="wks">
        {parts.map((it, at) => (
          <span key={at} className="wk" style={isBad ? { color: "var(--bad)" } : {}}>
            <WorkIcon kind={it.kind} /><span className="cut">{it.text}</span>
          </span>
        ))}
      </span>
      {time !== null && <span className="t">{took(time)}</span>}
    </>
  );
  return isOpen === null ? (
    <div className="fold" style={{ paddingLeft: 20 }}>{inside}</div>
  ) : (
    <button type="button" className="fold" aria-expanded={isOpen} onClick={press} style={{ width: "100%" }}>{inside}</button>
  );
}

const nameOf = (it: Servo.Block): string =>
  it.kind === "thought" ? (it.took_ms != null ? `Thought for ${took(it.took_ms)}` : "Thought")
  : (it.kind === "command" || it.kind === "shell") && it.description ? spelled(it.description)
  : spelled(it.text);
const isBad = (it: Servo.Block) =>
  (it.kind === "command" || it.kind === "shell") && (it.ran === "failed" || it.ran === "refused");

/** What a block has more to show of. */
function Inside({ block, level }: { block: Servo.Block; level: Servo.CommandLevel }): ReactNode {
  switch (block.kind) {
    case "thought": return <Thought text={block.markdown} isLive={block.state === "live"} />;
    case "agent":
    case "outside": return <Rich text={block.kind === "agent" ? block.markdown : block.message} />;
    case "hook": return <div className="out">{spelled(output(block.message))}</div>;
    case "command":
    case "shell": {
      const paper = <div className="out"><b>$ {spelled(block.command)}</b><Said it={block} /></div>;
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

function Said({ it }: { it: Servo.CommandBlock }) {
  const said = saidBy(it, true);
  return said ? <span>{spelled(said)}</span> : null;
}
const Printed = ({ it }: { it: Servo.CommandBlock }) => <>{spelled(saidBy(it, false))}</>;

function saidBy(it: Servo.CommandBlock, hasCode: boolean): string {
  const parts: string[] = [];
  if (it.output?.binary) parts.push("It printed data that is not text");
  else if (it.output) {
    const start = it.output.start ? `${output(it.output.start)}\n\n…\n\n` : "";
    parts.push((start + output(it.output.end)).replace(/^\n+|\n+$/g, ""));
  }
  if (it.problem) parts.push(it.problem.message);
  if (hasCode && it.exit_code) parts.push(`Exit code ${it.exit_code}`);
  return parts.filter(Boolean).join("\n");
}

const firstLine = (it: Servo.Block) =>
  it.kind === "command" || it.kind === "shell" ? spelled(it.command.trim().split("\n")[0]!) : null;

function FoldRow({ row, inside, at }: { row: Folded; inside: Blocked[]; at: Conversation }) {
  const { fold } = row;
  const level = at.transcript.detail.commands;
  return (
    <div style={{ display: "flex", flexDirection: "column" }}>
      <Work
        parts={fold.parts.length ? fold.parts : [{ kind: "command", text: spelled(fold.line) }]}
        time={fold.tookMs} isOpen={fold.isOpen} press={() => at.transcript.toggle(row.id)}
      />
      <Grow show={fold.isOpen}>
        <div className="kids">
          {inside.map((it) => {
            const { block } = it;
            const kind = kindOf(block);
            // The thought is what the owner opened the line for.
            if (block.kind === "thought" && block.markdown.trim()) {
              return <div key={it.id} className="kid"><WorkIcon kind="thought" /><Thought text={block.markdown} isLive={false} /></div>;
            }
            const time = tookOf(block);
            const line = (
              <>
                {kind && <WorkIcon kind={kind} />}
                <span style={{ textAlign: "left", ...(isBad(block) ? { color: "var(--bad)" } : {}) }}>{nameOf(block)}</span>
                {time !== null && <span className="t">{took(time)}</span>}
              </>
            );
            const can = opens(block);
            return (
              <div key={it.id} style={{ display: "flex", flexDirection: "column" }}>
                {can ? (
                  <button type="button" className="kidb" aria-expanded={it.isOpen} onClick={() => at.transcript.toggle(it.id)}>{line}</button>
                ) : <div className="kidb">{line}</div>}
                {can && <Grow show={it.isOpen}><div className="more" style={{ paddingTop: 6 }}><Inside block={block} level={level} /></div></Grow>}
              </div>
            );
          })}
        </div>
      </Grow>
    </div>
  );
}

/** What goes on now. */
function Live({ row, at }: { row: Blocked; at: Conversation }) {
  const { block } = row;
  const turns = useRef(0);
  const last = useRef(row.line);
  if (row.line !== last.current) {
    last.current = row.line;
    turns.current += 1;
  }
  const command = firstLine(block);
  const level = at.transcript.detail.commands;
  const isThought = block.kind === "thought";
  const line = (
    <>
      <Icon of="SPIN" />
      <span className={isThought ? "" : "cut"}>{isThought ? "Thinking" : nameOf(block)}</span>
      {isThought && !row.isOpen && row.line && (
        // Two names for one animation, so that it starts again with each line.
        <span key={turns.current % 2} className={`cut ${turns.current % 2 ? "in2" : "in"}`}>{spelled(row.line)}</span>
      )}
      <Clock since={block.at} />
    </>
  );
  return (
    <div className="in" style={{ display: "flex", flexDirection: "column", gap: 3 }}>
      {opens(block) ? (
        <button type="button" className={`now ${isThought ? "thinks" : ""}`} aria-expanded={row.isOpen} onClick={() => at.transcript.toggle(row.id)} style={{ display: "flex" }}>{line}</button>
      ) : <div className={`now ${isThought ? "thinks" : ""}`}>{line}</div>}
      {command && !row.isOpen && level !== "description" && <code className="cmd cut">{command}</code>}
      {opens(block) && <Grow show={row.isOpen}><div style={{ padding: "5px 0 0 24px" }}><Inside block={block} level={level} /></div></Grow>}
    </div>
  );
}

/** What the owner said. `sent` is on its way, and `block` is what Servo has of it. */
export function Message({ text: whole, sent = [], block, pictures, undo, nameOf }: {
  text: string; nameOf?: ((tag: string) => string | undefined) | undefined; sent?: Attached[]; block?: Servo.UserBlock; pictures?: Pictures; undo?: (() => void) | undefined;
}) {
  const { text, notes } = useMemo(() => split(whole), [whole]);
  const files = block?.attachments ?? [];
  const images = files.filter((it) => it.media_type.startsWith("image/"));
  const known = [
    ...sent.map((it) => it.tag.replace(/^@"?|"?(:[\d-]+)?$/g, "")), ...files.flatMap((it) => it.name ?? []),
    ...(block?.files ?? []).map((it) => it.path.replace(/^#/, "")),
  ];
  const names = [
    ...namesOf(text).filter((it) => known.some((path) => path === it.path || path.endsWith(`/${it.path}`))).map((it) => ({ ...it, isMark: false })),
    ...tagsIn(text).filter((it) => nameOf?.(it.tag)).map((it) => ({ ...it, path: it.tag, isMark: true })),
  ].sort((a, b) => a.from - b.from);
  // The text says the others.
  const rest = files.filter((it) => !images.includes(it) && !names.some((name) => it.name === name.path || it.name?.endsWith(`/${name.path}`)));
  const [isDone, copy] = useCopy(() => whole);
  return (
    <div className="mew">
      <span className="mact">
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
        <div className="me">
          {notes.map((it) => <span key={it.n} className="tagf"><span className="wnum">{it.n}</span><b>{spelled(nameOf?.(it.tag) ?? it.tag)}</b> {spelled(it.note)}</span>)}
          {rest.map((it, n) => <span key={n} className="tagf"><b>{spelled(it.name ?? "File")}</b></span>)}
          {names.map((it, n) => (
            <Fragment key={n}>{spelled(text.slice(names[n - 1]?.to ?? 0, it.from))}<span className={it.isMark ? "at onpage" : "at"}>{spelled(text.slice(it.from, it.to))}</span></Fragment>
          ))}
          {spelled(text.slice(names.at(-1)?.to ?? 0))}
        </div>
      </div>
    </div>
  );
}

function End({ it, cost, reply }: { it: Servo.TurnEndBlock; cost: string | null; reply: () => string }) {
  const [isDone, copy] = useCopy(reply);
  const stopped = it.stopped_by;
  return (
    <div className="fin">
      <span className="fi">{it.reason === "completed" ? <Icon of="CHECK" /> : it.reason === "error" ? <Icon of="CROSS" /> : <Icon of="STOP" />}</span>
      <span>{ended(it)}{stopped ? `: ${spelled(stopped.reason)}` : ""}</span>
      {cost && <span className="tx" style={{ display: "flex" }}>{cost}</span>}
      <button type="button" className="ib sm cpy" data-tip="Copy" aria-label="Copy the reply" onClick={copy}>
        <Icon of={isDone ? "CHECK" : "COPY"} />
      </button>
    </div>
  );
}

const Note = ({ text, hint, isWarning = false }: { text: string; hint?: string | null | undefined; isWarning?: boolean }) => (
  <div style={{ display: "flex", gap: 9, fontSize: 13, lineHeight: "20px", color: isWarning ? "var(--ink)" : "var(--dim)" }}>
    {isWarning && <i className="dot" style={{ marginTop: 6 }} />}
    {isWarning ? <Told text={text} hint={hint} /> : spelled(text)}
  </div>
);

/** What is wrong and what helps, labeled as in the terminal, with both texts in one column. */
export const Told = ({ text, hint, isError = false }: { text: string; hint?: string | null | undefined; isError?: boolean }) => (
  <span className="told">
    <b style={{ color: isError ? "var(--bad)" : "var(--need)" }}>{isError ? "Error:" : "Warning:"}</b>
    <span>{spelled(text)}</span>
    {hint && <><span className="hint">Hint:</span><span className="hint">{spelled(hint)}</span></>}
  </span>
);

/** A command that the owner ran, with what it printed. */
function Ran({ it, isLive, since }: { it: Servo.CommandBlock; isLive: boolean; since: string | null | undefined }) {
  const said = it.output?.end || it.output?.start || it.output?.binary || it.problem;
  const [isDone, copy] = useCopy(() => output([it.output?.start, it.output?.end].filter(Boolean).join("\n\n…\n\n")));
  const failed =
    it.timed_out ? "Took too long" : it.signal ? `Signal ${it.signal}` : it.exit_code ? `Exit code ${it.exit_code}`
    : it.ran === "failed" || it.ran === "refused" ? "Failed" : null;
  return (
    <section className="shl in" aria-label="A command you ran">
      <header>
        <span style={{ display: "flex", color: "var(--c8)" }}><Ui of="terminal" size={15} /></span>
        <code className="cut" title={spelled(it.command)}>{spelled(it.command)}</code>
        {said && !isLive && (
          <button type="button" className="ib sm cpy" aria-label="Copy the output" title="Copy the output" onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button>
        )}
        {failed && !isLive && <span style={{ color: "var(--bad)" }}>{failed}</span>}
        {isLive ? <><Icon of="SPIN" /><Clock since={since} /></> : it.took_ms != null && <span className="t">{took(it.took_ms)}</span>}
      </header>
      {said && <div style={{ position: "relative" }}><Pane most={240} isCommand followsEnd label="What it printed"><div className="shp"><Printed it={it} /></div></Pane></div>}
    </section>
  );
}

export const RowView = memo(
  function RowView({ whole, at, cost, remedies, next, reply, canUndo }: {
    /** Whether something ran after this message that can have changed files. */
    canUndo: boolean; whole: Whole; at: Conversation; cost: string | null; remedies: Remedy[]; next: Remedy | null; reply: () => string; level: string;
  }): ReactNode {
    if ("inside" in whole) return <FoldRow row={whole.row} inside={whole.inside} at={at} />;
    const { row } = whole;
    const { block } = row;
    const isLive = block.state === "live";
    switch (block.kind) {
      case "user": return <Message text={typedIn(block.message)} nameOf={(tag) => at.markedAs(tag, row.order)} block={block} pictures={at.pictures} undo={canUndo ? () => at.openUndo(block.message) : undefined} />;
      case "reply":
        return (
          <>
            {block.markdown && <Rich text={block.markdown} isLive={isLive} />}
            {block.cut && !isLive && <Note text={block.cut === "interrupted" ? "Stopped here" : `Cut short: ${block.cut}`} />}
          </>
        );
      case "turn_end": return <End it={block} cost={cost} reply={reply} />;
      case "failure":
        return (
          <section className="fail" aria-label="The turn failed">
            <span className="fi"><Icon of="CROSS" /></span>
            <Told isError text={block.text} hint={block.hint} />
            {remedies.length > 0 && (
              <span className="fb">
                {remedies.map((it) => <button key={it} type="button" className={`ch ${it === next ? "go" : "sml"}`} style={it === next ? { height: 30 } : undefined} onClick={() => void at.take(it)}>{remedyName(it)}</button>)}
              </span>
            )}
          </section>
        );
      case "warning": return <Note text={block.text} hint={block.hint} isWarning />;
      case "shell": return <Ran it={block} isLive={isLive} since={block.at} />;
      case "thought":
      case "command":
      case "agent":
      case "hook":
      case "skill":
      case "question":
      case "outside": {
        // What a page says about the annotations of the message before it, which that names already.
        if (block.kind === "outside" && block.from === FROM && at.isBeside(row.order) && readBeside(block.message)) return null;
        if (isLive && !(block.kind === "command" && block.ran === "job")) return <Live row={row} at={at} />;
        const can = opens(block);
        const line = firstLine(block);
        const level = at.transcript.detail.commands;
        return (
          <div style={{ display: "flex", flexDirection: "column" }}>
            <Work
              parts={[{ kind: kindOf(block) ?? "agent", text: nameOf(block) }]} time={tookOf(block)}
              isOpen={can ? row.isOpen : null} isBad={isBad(block)} press={() => at.transcript.toggle(row.id)}
            />
            {line && !row.isOpen && !row.isFold && level !== "description" && <code className="cmd cut line1">{line}</code>}
            {can && <Grow show={row.isOpen}><div style={{ padding: "8px 0 0 20px" }}><Inside block={block} level={level} /></div></Grow>}
          </div>
        );
      }
      default: return <Note text={block.text} />;
    }
  },
  (one, other) =>
    one.canUndo === other.canUndo && one.cost === other.cost && one.level === other.level && one.at === other.at &&
    one.remedies.join() === other.remedies.join() && one.next === other.next && one.whole.row === other.whole.row &&
    ("inside" in one.whole ? one.whole.inside : []).every((it, n) => it === ("inside" in other.whole ? other.whole.inside[n] : null)) &&
    ("inside" in one.whole ? one.whole.inside.length : 0) === ("inside" in other.whole ? other.whole.inside.length : 0),
);
