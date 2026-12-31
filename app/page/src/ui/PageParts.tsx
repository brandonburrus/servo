import type * as Servo from "servo-protocol";
import { Fragment, type ReactNode, createContext, useContext, useMemo, useState } from "react";
import { colored } from "../model/colors";
import { Diff, languageOf } from "../model/diff";
import { destination } from "../model/rich";
import { output, spelled } from "../model/seen";
import { capital, sentence } from "../model/words";
import { Icon } from "./icons";
import { Lines } from "./Lines";
import { Grow } from "./Parts";
import { OpenLink, Rich } from "./Rich";

const TONES: Record<string, string> = {
  prose: "--ink", heading: "--ink", accent: "--accent", key: "--accent", steer: "--accent", user: "--accent", paste: "--c2",
  queued: "--need", warn: "--need", alert: "--bad", agent: "--c3", workflow: "--flow", session: "--c13", shell: "--c8",
  github_open: "--ok", github_merged: "--c3", github_closed: "--bad",
};
export const toneOf = (role: Servo.Role | null | undefined) => `var(${TONES[role ?? "dim"] ?? "--dim"})`;

/** A value begins small in the terminal. One that begins with a command or a name stays, so only words that begin a text of Servo's are here. */
const PLAIN = /^(yes|no|on|off|never|none|nobody|not|user|project|your|the|as|a|an|asks|allowed|refused|unknown|any|every|only)(?=[ ,.]|$)/u;
const valued = (text: string) => (PLAIN.test(text) ? capital(text) : text);

/** Some text in the color of its job. */
export const Cell = ({ it }: { it: Servo.BrowserCell }) =>
  it.text === "✓" ? <span className="mk1" role="img" aria-label="Yes" style={{ color: "var(--ok)" }}><Icon of="CHECK" /></span>
  : it.text ? <span style={{ color: toneOf(it.tone) }}>{spelled(it.text)}</span> : null;

export function Spans({ spans }: { spans: Servo.PromptAdornmentSpan[] }) {
  const open = useContext(OpenLink);
  return (
    <span className="spans">
      {spans.map((it, at) => {
        const link = it.link ? destination(it.link) : null;
        if (it.turning) return <Icon key={at} of="SPIN" />;
        const style = { color: toneOf(it.role) };
        return link
          ? <button key={at} type="button" className="plink" style={style} title={link} onClick={() => open(link)}>{spelled(it.text)}</button>
          : <span key={at} style={style}>{spelled(it.text)}</span>;
      })}
    </span>
  );
}

function Code({ text, language, line, isNumbered = false }: { text: string; language?: string | null | undefined; line?: number | null | undefined; isNumbered?: boolean }) {
  const lines = useMemo(() => colored(text.replace(/\n$/, ""), language), [text, language]);
  return (
    <div className="pcode scroll" tabIndex={0}>
      {lines.map((parts, at) => (
        <div key={at} className={line === at + 1 ? "on" : ""}>
          {isNumbered && <i>{at + 1}</i>}
          <span>{parts.map((it, n) => <span key={n} style={it.color ? { color: `var(${it.color})` } : {}}>{spelled(it.text)}</span>)}{"\n"}</span>
        </div>
      ))}
    </div>
  );
}

function Changed({ part }: { part: Servo.PagePartDiff }) {
  const { diff, path } = part;
  const lines = useMemo(() => (diff.kind === "hunks" ? new Diff(diff.hunks, languageOf(path)) : null), [diff, path]);
  if (!lines) return <p className="pnote">{diff.kind === "binary" ? "It isn't text, so there are no lines to show." : "Its lines can't be shown here."}</p>;
  return <Lines diff={lines} columns={1} most={360} label={`The lines of ${path}`} />;
}

export const Counts = ({ counts }: { counts: Servo.LineCounts | null | undefined }) =>
  counts ? (
    <span className="pcounts"><span style={{ color: "var(--ok)" }}>+{counts.added}</span> <span style={{ color: "var(--bad)" }}>−{counts.removed}</span></span>
  ) : null;

/** What parts can lead to, on a page that takes it. */
export const Leads = createContext<{
  go?: (row: number | null, sheet: Servo.Sheet | null) => void;
  act?: (action: string, id: string) => void;
}>({});

function Fold({ part }: { part: Servo.PagePartFold }) {
  const [isOpen, setOpen] = useState(!!part.open);
  return (
    <div className="pfold">
      <button type="button" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>
        <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span>
        <span style={{ flex: "none" }}>{spelled(part.name)}</span>
        <span className="cut" style={{ flex: 1, color: "var(--dim)" }}>{!isOpen && part.preview ? spelled(part.preview) : ""}</span>
        <span className="sm2">{[part.new ? "New" : "", part.size ?? ""].filter(Boolean).join(", ")}</span>
      </button>
      <Grow show={isOpen}><div style={{ padding: "4px 0 8px 22px" }}><PageParts parts={part.parts} /></div></Grow>
    </div>
  );
}

function Part({ it }: { it: Servo.PagePart }): ReactNode {
  const leads = useContext(Leads);
  switch (it.type) {
    case "text": if (it.text.startsWith("• ")) return <p className="ptext pitem"><i>•</i>{spelled(it.text.slice(2))}</p>;
      return it.language ? <Code text={it.text} language={it.language} /> : it.text.trim() ? <p className="ptext">{spelled(it.text)}</p> : null;
    case "source": return <Code text={it.text} language={it.language} line={it.line} isNumbered />;
    case "note": return <p className="pnote">{spelled(sentence(it.text))}</p>;
    case "markdown": return <Rich text={it.text} />;
    case "spans": return <p className="ptext"><Spans spans={it.spans} /></p>;
    case "rule": return <hr className="prule" />;
    case "heading":
      return (
        <h3 className="phead" style={it.tone ? { color: toneOf(it.tone) } : {}}>
          {spelled(sentence(it.text))} <Counts counts={it.counts} />{it.note && <span className="sm2">{spelled(it.note)}</span>}
        </h3>
      );
    case "command": return <div className="out"><b>$ {spelled(it.text)}</b></div>;
    case "output": return <div className="out"><span>{spelled(output(it.text))}</span></div>;
    case "preview":
      return <section className="out" aria-label={it.title}><span className="ptitle">{spelled(it.title)}</span><span>{spelled(output(it.text))}</span></section>;
    case "bar":
      return (
        <div className="pbar">
          <span className="cut">{spelled(it.name)}</span>
          <i>{it.fill.map(([from, length], at) => <b key={at} style={{ left: `${from / 10}%`, width: `${Math.max(length / 10, 0.4)}%`, background: toneOf(it.tone) }} />)}</i>
          <span>{spelled(it.value)}</span>
        </div>
      );
    case "link":
      return (
        <button type="button" className="plink" style={{ alignSelf: "flex-start" }} onClick={() => leads.go?.(it.row ?? null, it.sheet ?? null)}>{spelled(it.text)}</button>
      );
    case "entry":
      return (
        <div className="pentry">
          <Cell it={it.mark} /><span>{spelled(it.name)}</span><span className="cut" style={{ flex: 1, color: "var(--dim)" }}>{spelled(it.text)}</span>
          {it.value && <span className="sm2">{spelled(it.value)}</span>}
          <button type="button" className="tx tink" onClick={() => leads.act?.(it.action, it.id)}>{spelled(it.label)}</button>
        </div>
      );
    case "record":
      return (
        <details className="precord">
          <summary><span className="sm2">{it.seq}</span> <code>{spelled(it.kind)}</code> <span className="sm2">{it.clock}</span></summary>
          {it.json && <Code text={pretty(it.json)} language="json" />}
        </details>
      );
    case "fold": return <Fold part={it} />;
    case "file":
      return (
        <div className="pfile">
          <span className="cut" title={it.path} style={{ flex: 1 }}>{spelled(it.path)}</span>
          {it.note && <span className="sm2">{spelled(it.note)}</span>}<Counts counts={it.counts} />
        </div>
      );
    case "diff": return <Changed part={it} />;
    // The app has a button for what a key does in the terminal.
    case "key_hint":
    default: return null;
  }
}

const pretty = (json: string) => {
  try {
    return JSON.stringify(JSON.parse(json), null, 2);
  } catch {
    return json;
  }
};

/** What a command says on a page. Neighboring facts stand in one table. */
export function PageParts({ parts }: { parts: Servo.PagePart[] }) {
  const groups: (Servo.PagePart | Servo.PagePartField[])[] = [];
  for (const it of parts) {
    const last = groups.at(-1);
    if (it.type !== "field") groups.push(it);
    else if (Array.isArray(last)) last.push(it);
    else groups.push([it]);
  }
  return (
    <div className="pparts">
      {groups.map((it, at) =>
        Array.isArray(it) ? (
          <dl key={at}>
            {it.map((one, n) => (
              <Fragment key={n}><dt>{spelled(one.name)}</dt><dd style={{ color: toneOf(one.tone ?? "prose") }}>{spelled(valued(one.value))}</dd></Fragment>
            ))}
          </dl>
        ) : <Part key={at} it={it} />)}
    </div>
  );
}
