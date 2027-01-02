import type { Table } from "mdast";
import { type ReactNode, useContext, useMemo, useRef, useState } from "react";
import { type FileDiff, type Kind, type Leaf, type Message, commandsIn, filesOf, foldersOf, forTerminal, levelIn, libraryRuns, messagesOf, rowsOf, shellOf, traceOf } from "../model/blocks";
import { type Colored, colored, inked } from "../model/colors";
import { runsWhen } from "../model/cron";
import { Diff, type Line, languageOf } from "../model/diff";
import { paperOf } from "../model/latex";
import { aboutToken, secretsOf } from "../model/secrets";
import { spelled, spelledCode } from "../model/seen";
import { LINES_MOST, askedFor, csvOf, markdownOf, numberIn, piecesOf, placeIn } from "../model/spoken";
import { Counts } from "./Changes";
import { AllButtons, Box, CopyButton, useCut } from "./Box";
import { Data, Records, useData } from "./Data";
import { FileIcon, Named } from "./FileIcon";
import { Ui } from "./icons";
import { Preview, Seen } from "./Preview";
import { PullsNear } from "./PullLinks";
import { Blocks, Grid, Unended } from "./Rich";
import { SpokenRef, opens, useSpoken } from "./SpokenLinks";

const inkOf = (line: Colored[]) => line.map((it, n) => <span key={n} style={inked(it.color)}>{it.text}</span>);

/** A block of code in a conversation as what it is. `title` is its file or its language. */
export function Special({ kind, code, language, title, isNamed }: { kind: Kind; code: string; language: string | null; title: ReactNode; isNamed: boolean }) {
  switch (kind) {
    case "records": return <Records code={code} title={title} />;
    case "secret": return <Keys code={code} language={language?.toLowerCase() ?? ""} title={title || <Named language="secret" says="Secret" />} />;
    case "cron": return <Cron code={code} title={title} />;
    case "paper": return <Paper code={code} title={title} />;
    case "data": return <Data code={code} language={language!} title={title} />;
    case "diff": return <Changed code={code} />;
    case "shell": return <Shell code={code} title={title || <Named language="shell" says="Shell" />} isFile={isNamed} />;
    case "trace": return <Trace code={code} />;
    case "log": return <Log code={code} title={isNamed || language === "syslog" ? title : <Named language="log" says="Log" />} isSystem={language === "syslog"} />;
    case "table": return <Sheet code={code} language={language!} title={isNamed ? title : null} />;
    case "svg": case "page": return <Shown code={code} isPage={kind === "page"} title={isNamed ? title : <Named language={kind === "svg" ? "svg" : "html"} says={kind === "svg" ? "SVG" : "HTML"} />} />;
    case "http": return <Http code={code} language={language!} title={title} />;
    case "tree": return <Folders code={code} />;
  }
}

// Changes

function Changed({ code }: { code: string }) {
  const files = useMemo(() => filesOf(code), [code]);
  return (
    <div className="dif">
      <span className="cbs"><CopyButton text={() => code} name="Copy the diff" /></span>
      {files.map((it, n) => <ChangedFile key={n} it={it} />)}
    </div>
  );
}

function ChangedFile({ it }: { it: FileDiff }) {
  const near = useContext(PullsNear)!;
  const known = useSpoken(askedFor(it.path))?.thing;
  const diff = useMemo(() => new Diff(it.hunks, languageOf(it.path)), [it]);
  const own = useRef<HTMLElement>(null);
  const [isShut, setShut] = useState(false);
  const rows = diff.rows(1);
  const cut = useCut(rows.length, own);
  const shows = !isShut || cut.isSought;
  const name = <><FileIcon path={it.path} size={16} /><span className="cut">{spelled(it.path)}</span></>;
  return (
    <section ref={own} data-seek>
      <div className="dfh">
        <button type="button" className="dar" disabled={!!it.note} aria-expanded={shows} aria-label={`${shows ? "Hide" : "Show"} what changes in ${spelled(it.path)}`} onClick={() => setShut(shows)}><Ui of="chevron-down" size={12} /></button>
        {known?.is === "file" ? <button type="button" className="cbf" title="Open this file" onClick={() => opens(near.at, known.path, null)}>{name}</button> : <span className="cbf">{name}</span>}
        <span className="dfc">{it.note ? spelled(it.note) : <Counts of={it} />}</span>
      </div>
      <div className="scroll dfs" hidden={!shows}>
        <div>
          {rows.map((row, at) => (row.kind === "gap" ? <div key={at} className="ln gap" hidden={cut.isOut(at)}><span className="n">⋯</span><span className="k" /><span>{spelled(row.name)}</span></div>
            : row.kind === "line" && <ChangedLine key={at} line={row.line} diff={diff} isOut={cut.isOut(at)} />))}
        </div>
      </div>
      {shows && cut.button}
    </section>
  );
}
const ChangedLine = ({ line, diff, isOut }: { line: Line; diff: Diff; isOut: boolean }) => (
  <div className={`ln ${line.side === "after" ? "a" : line.side === "before" ? "d" : ""}`} hidden={isOut}>
    <span className="n">{line.n}</span><span className="k">{line.side === "after" ? "+" : line.side === "before" ? "−" : ""}</span>
    <span className="dfw">{inkOf(diff.colorsOf(line))}</span>
  </div>
);

// Commands, and what programs say

function Shell({ code, title, isFile }: { code: string; title: ReactNode; isFile: boolean }) {
  const { at } = useContext(PullsNear)!;
  const own = useRef<HTMLFieldSetElement>(null);
  const { lines, colors } = useMemo(() => {
    const lines = shellOf(code);
    return { lines, colors: colored(spelledCode(lines.map((it) => it.text).join("\n")), "bash") };
  }, [code]);
  const cut = useCut(lines.length, own);
  const puts = useMemo(() => (isFile ? null : forTerminal(code)), [code, isFile]);
  const many = commandsIn(code).includes("\n");
  return (
    <Box
      own={own} title={title} copies={() => commandsIn(code)} name={many ? "Copy the commands" : "Copy the command"} isCut={cut.isCut} foot={cut.button}
      buttons={puts && at.terminals && (
        <button type="button" className="ib sm" aria-label="Put it in the terminal" title="Put it in the terminal, without running it" onClick={() => at.putsInTerminal(puts)}><Ui of="square-terminal" size={16} /></button>
      )}
    >
      <pre>{lines.map((it, n) => (
        <div key={n} className="cdl" hidden={cut.isOut(n)}>
          {it.sign && <span className="sgn">{it.sign}</span>}
          {it.isCommand ? inkOf(colors[n] ?? []) : <span className="shd">{spelledCode(it.text)}</span>}
        </div>
      ))}</pre>
    </Box>
  );
}

/** Words in which the files of the project are links. */
const Words = ({ text }: { text: string }) =>
  piecesOf(text).map(({ text, name }, n) => (name ? <SpokenRef key={n} text={text} name={name}>{spelledCode(text)}</SpokenRef> : spelledCode(text)));

/** The language whose program failed, for its icon. */
const speaks = (code: string) =>
  /^Traceback/m.test(code) ? "python" : /panicked at /.test(code) ? "rust" : /^goroutine \d+/m.test(code) ? "go" : /\.(?:java|kt|scala):\d+\)/.test(code) ? "java" : /\.(?:[cm]?[jt]sx?):\d+|node:/.test(code) ? "javascript" : null;
function Trace({ code }: { code: string }) {
  const own = useRef<HTMLFieldSetElement>(null);
  const lines = useMemo(() => traceOf(code), [code]);
  const runs = useMemo(() => libraryRuns(lines), [lines]);
  const [open, setOpen] = useState<ReadonlySet<number>>(new Set());
  const cut = useCut(lines.length - runs.reduce((sum, it) => sum + it.to - it.from - 1, 0), own);
  let at = 0;
  const drawn: ReactNode[] = [];
  const line = (n: number, isOut: boolean) => {
    const { parts, isError, isOutside } = lines[n]!;
    return (
      <div key={n} className={`cdl ${isError ? "tre" : isOutside ? "shd" : ""}`} hidden={isOut}>
        {parts.map((it, k) => {
          const name = it.isPlace && !isOutside ? askedFor(placeIn(it.text).path) : null;
          return name ? <SpokenRef key={k} text={it.text} name={name}>{spelledCode(it.text)}</SpokenRef> : <span key={k} className={!isError && parts.length > 1 ? "shd" : undefined}>{spelledCode(it.text)}</span>;
        })}
      </div>
    );
  };
  // Python says at the end what went wrong, which always shows.
  const last = lines.findLastIndex((it) => it.isError);
  for (let n = 0; n < lines.length; n += 1) {
    const run = runs.find((it) => it.from === n);
    const isOut = cut.isOut(at);
    at += 1;
    if (!run) {
      drawn.push(line(n, isOut && n !== last));
      continue;
    }
    const isOpen = open.has(run.from);
    drawn.push(
      <div key={`run ${n}`} className="cdl" hidden={isOut}>
        <button type="button" className="dsay" aria-expanded={isOpen || cut.isSought} onClick={() => setOpen(new Set(isOpen ? [...open].filter((it) => it !== run.from) : [...open, run.from]))}>
          {run.count} calls in libraries
        </button>
      </div>,
    );
    for (; n < run.to; n += 1) drawn.push(line(n, isOut || !(isOpen || cut.isSought)));
    n -= 1;
  }
  return <Box own={own} title={<Named language={speaks(code)} says="Stack trace" />} copies={() => code} className="trc" isCut={cut.isCut && last < 0} foot={cut.button}><pre>{drawn}</pre></Box>;
}

const LEVEL = { error: ["lge", "var(--bad)"], warning: ["lgw", "var(--need)"], info: ["", "var(--blue)"], debug: ["", "var(--dim)"] } as const;
function Log({ code, title, isSystem }: { code: string; title: ReactNode; isSystem: boolean }) {
  const own = useRef<HTMLFieldSetElement>(null);
  const lines = useMemo(() => code.split("\n").map((text) => ({ text, it: levelIn(text, isSystem) })), [code, isSystem]);
  const cut = useCut(lines.length, own);
  return (
    <Box own={own} title={title} copies={() => code} name="Copy the log" className="trc" isCut={cut.isCut} foot={cut.button}>
      <pre className="lgs">{lines.map(({ text, it }, n) => (
        <div key={n} className={`cdl ${it ? LEVEL[it.level][0] : ""}`} hidden={cut.isOut(n)}>
          {it ? <><span className="shd">{spelledCode(text.slice(0, it.from))}</span><b style={{ color: LEVEL[it.level][1] }}>{text.slice(it.from, it.to)}</b><Words text={text.slice(it.to)} /></> : <Words text={text} />}
        </div>
      ))}</pre>
    </Box>
  );
}

// Values, drawings, and pages

const cell = (value: string) => ({ type: "tableCell" as const, children: [{ type: "text" as const, value }] });
/** Values with commas between them, as a table. */
function Sheet({ code, language, title }: { code: string; language: string; title: ReactNode }) {
  const { table, rows } = useMemo(() => {
    const rows = rowsOf(code, language);
    const align = rows[0]!.map((_, n) => {
      const all = rows.slice(1).map((it) => it[n] ?? "").filter(Boolean);
      return all.length && all.every((it) => numberIn(it) !== null) ? "right" as const : null;
    });
    const table: Table = { type: "table", align, children: rows.map((row) => ({ type: "tableRow", children: row.map(cell) })) };
    return { table, rows };
  }, [code, language]);
  const sorted = (order: number[]) => [rows[0]!, ...order.map((n) => rows[n + 1]!)];
  const grid = <Grid table={table} most copies={{ markdown: (order) => markdownOf(sorted(order), table.align ?? []), csv: (order) => csvOf(sorted(order)) }} />;
  return title ? <div className="tbn2"><div className="tbf">{title}</div>{grid}</div> : grid;
}

function Shown({ code, isPage, title }: { code: string; isPage: boolean; title: ReactNode }) {
  const lines = useMemo(() => colored(spelledCode(code), "xml"), [code]);
  return <Preview code={code} isPage={isPage} title={title} count={lines.length} lines={(isOut) => lines.map((it, n) => <div key={n} className="cdl" hidden={isOut(n)}>{inkOf(it)}</div>)} />;
}

// Calls over HTTP

const METHODS: Record<string, string> = { POST: "var(--ok)", PUT: "var(--need)", PATCH: "var(--need)", DELETE: "var(--bad)" };
const colorOf = (status: string) => ({ 2: "var(--ok)", 3: "var(--blue)", 4: "var(--need)", 5: "var(--bad)" })[status[0]!] ?? "var(--dim)";

const Http = ({ code, language, title }: { code: string; language: string; title: ReactNode }) => {
  const all = useMemo(() => messagesOf(code, language), [code, language]);
  return <Box title={title} copies={() => code} className="dat"><div className="hpa">{all.map((it, n) => <Said key={n} it={it} />)}</div></Box>;
};
function Said({ it }: { it: Message }) {
  const { asks, answers } = it;
  return (
    <section className="hpt">
      <pre>
        {asks && <div className="dln"><b style={{ color: METHODS[asks.method] ?? "var(--blue)" }}>{asks.method}</b> {spelled(asks.to)}{asks.version && <span className="shd"> {asks.version}</span>}</div>}
        {answers && <div className="dln"><b style={{ color: colorOf(answers.status) }}>{answers.status}{answers.says && ` ${spelled(answers.says)}`}</b><span className="shd"> {answers.version}</span></div>}
        {it.headers.map(({ name, value }, n) => <div key={n} className="dln"><span className="shd">{name}</span>{spelled(value)}</div>)}
      </pre>
      {it.body && (it.isData ? <DataBody text={it.body} /> : <TextBody text={it.body} />)}
    </section>
  );
}
function DataBody({ text }: { text: string }) {
  const own = useRef<HTMLDivElement>(null);
  const { rows, cut } = useData(text, "json", own);
  return <div ref={own} data-seek className={`hbd ${cut.isCut ? "cut1" : ""}`}><pre>{rows}</pre>{cut.button}</div>;
}
function TextBody({ text }: { text: string }) {
  const own = useRef<HTMLDivElement>(null);
  const lines = text.split("\n");
  const cut = useCut(lines.length, own);
  return <div ref={own} data-seek className={`hbd ${cut.isCut ? "cut1" : ""}`}><pre>{lines.map((it, n) => <div key={n} className="dln" hidden={cut.isOut(n)}>{spelledCode(it)}</div>)}</pre>{cut.button}</div>;
}

// Folders

/** So many levels of folders show at first. */
const LEVELS = 3;
/** Which rows show while the folders are open that `isOpen` says. */
function shownIn(leaves: Leaf[], isOpen: (n: number) => boolean): boolean[] {
  let shut = Infinity;
  return leaves.map((it, n) => {
    if (it.depth <= shut) shut = Infinity;
    const is = shut === Infinity;
    if (is && it.isFolder && !isOpen(n)) shut = it.depth;
    return is;
  });
}
function Folders({ code }: { code: string }) {
  const { at } = useContext(PullsNear)!;
  const own = useRef<HTMLFieldSetElement>(null);
  const { top, leaves, begins } = useMemo(() => {
    const { top, leaves } = foldersOf(code);
    return { top, leaves, begins: shownIn(leaves, (n) => leaves[n]!.depth < LEVELS).flatMap((is, n) => (is ? [n] : [])) };
  }, [code]);
  const [pressed, setPressed] = useState<ReadonlyMap<number, boolean>>(new Map());
  const cut = useCut(begins.length, own, { what: "row" });
  const isOpen = (n: number) => cut.isSought || (pressed.get(n) ?? leaves[n]!.depth < LEVELS);
  const shows = shownIn(leaves, isOpen);
  const end = cut.isCut ? begins[LINES_MOST]! : Infinity;
  const folders = leaves.flatMap((it, n) => (it.isFolder ? [n] : []));
  const all = folders.length > 0 && (
    <AllButtons
      isAllOpen={!cut.isCut && folders.every(isOpen)} isAllShut={!folders.some(isOpen)}
      turn={(is) => (setPressed(new Map(folders.map((n) => [n, is]))), is && cut.opens())}
    />
  );
  // The top is often the project itself, which has no folder of that name.
  const isProject = top === null || /^\.?$/.test(top) || [at.root, at.cwd, at.repository.name ?? ""].some((it) => it.replace(/\/+$/, "").endsWith(`/${top}`));
  return (
    <Box own={own} title={<span className="cbf"><Ui of="folder-tree" size={14} /><span>Folders</span></span>} copies={() => code} name="Copy the folders" buttons={all} foot={cut.button}>
      <div className="trl">
        {leaves.map((it, n) => (
          <LeafRow key={n} it={it} path={isProject ? it.path : `${top}/${it.path}`} isOut={!shows[n] || n >= end} isOpen={isOpen(n)} flip={() => setPressed(new Map(pressed).set(n, !isOpen(n)))} />
        ))}
      </div>
    </Box>
  );
}
function LeafRow({ it, path, isOut, isOpen, flip }: { it: Leaf; path: string; isOut: boolean; isOpen: boolean; flip: () => void }) {
  const near = useContext(PullsNear)!;
  const known = useSpoken(it.isFolder || !it.path ? null : askedFor(path))?.thing;
  const inside = <>{it.isFolder ? <Ui of={isOpen ? "folder-open" : "folder"} size={16} color="var(--dim)" /> : <FileIcon path={it.name} size={16} />}<span className="trn">{spelled(it.name)}</span></>;
  return (
    <div className="trw" hidden={isOut}>
      {Array.from({ length: it.depth }, (_, n) => <i key={n} />)}
      {it.isFolder ? <button type="button" className="trb" aria-expanded={isOpen} onClick={flip}>{inside}</button>
        : known?.is === "file" ? <button type="button" className="trb tri" title="Open this file" onClick={() => opens(near.at, known.path, null)}>{inside}</button> : <span className="trb">{inside}</span>}
      {it.note && <span className="trs cut">{spelled(it.note)}</span>}
    </div>
  );
}

// Files with keys in them

/** Values stay hidden until somebody asks for them. What is copied has them. */
function Keys({ code, language, title }: { code: string; language: string; title: ReactNode }) {
  const own = useRef<HTMLFieldSetElement>(null);
  const { rows, count, token } = useMemo(() => {
    const lines = secretsOf(code, language);
    const colors = colored(spelledCode(code), language);
    // The lines of a key are one thing to show.
    const rows: { from: number; lines: typeof lines; colors: Colored[][] }[] = [];
    for (const [at, line] of lines.entries()) {
      const last = rows.at(-1);
      const isWhole = (it: (typeof lines)[number] | undefined) => it?.length === 1 && it[0]!.isHidden;
      if (last && isWhole(line) && line[0]!.name && last.lines.at(-1)!.at(-1)!.name === line[0]!.name) {
        last.lines.push(line);
        last.colors.push(colors[at] ?? []);
      } else rows.push({ from: at, lines: [line], colors: [colors[at] ?? []] });
    }
    return { rows, count: lines.flat().filter((it) => it.isHidden).length, token: language === "jwt" || /^\s*eyJ/.test(code) ? aboutToken(code) : null };
  }, [code, language]);
  const [shown, setShown] = useState<ReadonlySet<number>>(new Set());
  // One by one or by the eye, it is the same: once all of them show, the eye hides them.
  const secret = rows.flatMap((it) => (it.lines[0]!.some((one) => one.isHidden) ? [it.from] : []));
  const isAll = secret.every((it) => shown.has(it));
  const [was, setWas] = useState(code);
  if (was !== code) {
    setWas(code);
    // What was shown is what was asked for, and never what came in its place.
    if (!code.startsWith(was)) setShown(new Set());
  }
  const cut = useCut(rows.length, own, { what: "row" });
  return (
    <Box
      own={own} title={title} copies={() => code} name="Copy it with its values" isCut={cut.isCut} foot={cut.button}
      buttons={count > 0 && (
        <button type="button" className="ib sm" aria-pressed={isAll} aria-label={isAll ? "Hide the values" : "Show the values"} title={isAll ? "Hide the values" : "Show the values"} onClick={() => setShown(new Set(isAll ? [] : secret))}>
          <Ui of={isAll ? "eye-off" : "eye"} size={16} />
        </button>
      )}
    >
      <pre>
        {rows.map(({ from, lines, colors }, n) => {
          const isShown = shown.has(from);
          const hides = (key: number, name: string | undefined) => (
            <button key={key} type="button" className="sch" aria-label={`Show ${name?.startsWith("the ") ? name : name ? `the value of ${name}` : "this line"}`} title="Show it" onClick={() => setShown(new Set([...shown, from]))}>
              {"•".repeat(10)}{lines.length > 1 && <small>{lines.length} lines</small>}
            </button>
          );
          return (
            <div key={from} className="cdl" hidden={cut.isOut(n)}>
              {lines[0]!.some((it) => it.isHidden) && isShown
                ? lines.map((line, k) => <div key={k}>{line.map((it, m) => <span key={m} className={it.isHidden ? "scv" : "shn"}>{spelledCode(it.text)}</span>)}</div>)
                : lines[0]!.some((it) => it.isHidden) ? lines[0]!.map((it, m) => (it.isHidden ? hides(m, it.name) : <span key={m} className="shn">{spelledCode(it.text)}</span>))
                : inkOf(colors[0]!)}
            </div>
          );
        })}
      </pre>
      {token && (
        <div className="sab">
          {shown.size > 0 && token.parts.map((it, n) => <pre key={n}>{colored(spelledCode(it), "json").map((line, at) => <div key={at}>{inkOf(line)}</div>)}</pre>)}
          <span>{token.says.join(" · ")}</span>
        </div>
      )}
    </Box>
  );
}

// Times, and papers

function Cron({ code, title }: { code: string; title: ReactNode }) {
  const own = useRef<HTMLFieldSetElement>(null);
  const { lines, says, width } = useMemo(() => {
    const own = code.split("\n");
    const says = own.map(runsWhen);
    return { lines: colored(spelledCode(code), "crontab"), says, width: Math.min(64, Math.max(0, ...own.map((it, n) => (says[n] ? it.length : 0)))) };
  }, [code]);
  const cut = useCut(lines.length, own);
  return (
    <Box own={own} title={title} copies={() => code} isCut={cut.isCut} foot={cut.button}>
      <pre>{lines.map((line, n) => <div key={n} className="cdl" hidden={cut.isOut(n)}>{says[n] ? <span className="crn" style={{ minWidth: `${width}ch` }}>{inkOf(line)}</span> : inkOf(line)}{says[n] && <span className="crs">{says[n]}</span>}</div>)}</pre>
    </Box>
  );
}

/** A text in LaTeX as it reads. */
function Paper({ code, title }: { code: string; title: ReactNode }) {
  const isOpen = useContext(Unended);
  const lines = useMemo(() => colored(spelledCode(code), "latex"), [code]);
  const parts = useMemo(() => (isOpen ? [] : paperOf(code)), [code, isOpen]);
  return (
    <Seen code={code} title={title} count={lines.length} lines={(isOut) => lines.map((it, n) => <div key={n} className="cdl" hidden={isOut(n)}>{inkOf(it)}</div>)} starts>
      {parts.length ? () => <div className="ppr"><PullsNear.Provider value={null}><Blocks of={parts} /></PullsNear.Provider></div> : null}
    </Seen>
  );
}
