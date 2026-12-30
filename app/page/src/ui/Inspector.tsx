import type * as Servo from "servo-protocol";
import { type KeyboardEvent, type ReactNode, createContext, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type Form, Inspector as Steps, type Step } from "../model/inspector";
import { jsonLines } from "../model/json-lines";
import type { Place } from "../model/place";
import { output, spelled } from "../model/seen";
import { Problem } from "../model/server";
import { type Section, type Sent, detailsOf, reviewOf, sectionsOf, sentOf, verdictOf } from "../model/sheet";
import { useStore } from "../model/store";
import { Again as Arrows, ComingRows, ComingText } from "./Coming";
import { Icon, Ui } from "./icons";
import { PageParts, toneOf } from "./PageParts";
import { useCopy } from "./Parts";
import { Segments } from "./Segments";

const NAMES: Record<Form, string> = {
  details: "Details", request: "Sent to the model", request_body: "Raw request", review: "Reviewer", records: "Log records",
};
/** A row with the space after it, and the space before one that begins something. */
const ROW = 33;
const GAP = 8;
/** Below this, the list and the step have no room beside each other. */
const NARROW = 900;
/** How many lines of a raw request are drawn at once. */
const LINES = 600;

const TONES: Record<string, string> = { steer: "var(--blue)", user: "var(--ok)", prose: "var(--ink)" };
const colorOf = (it: Servo.BrowserCell) => TONES[it.tone] ?? toneOf(it.tone);
/** A dot that small says nothing at a glance. */
const glyphOf = (mark: Servo.BrowserCell) => (mark.text === "·" ? "○" : mark.text);

const Leads = createContext<Steps>(null!);

/** Each step of a session, with what was sent for it and what the log has of it. */
export function Inspector({ it, place }: { it: Steps; place: Place }) {
  useStore(it);
  const own = useRef<HTMLDivElement>(null);
  const { browser, problem, isNarrow } = it;
  useLayoutEffect(() => {
    const box = own.current!.parentElement!;
    const see = () => it.fits(box.clientWidth < NARROW);
    see();
    const eye = new ResizeObserver(see);
    eye.observe(box);
    return () => eye.disconnect();
  }, [it]);
  // The keyboard goes to the step that is chosen, when the list is new or another one.
  useEffect(() => {
    if (it.calls) (own.current!.querySelector<HTMLElement>(".ibk") ?? own.current!.querySelector<HTMLElement>(".ilist"))?.focus({ preventScroll: true });
  }, [it, it.calls]);
  const enter = (at: number) => place.inspectAgent(it.keyOf(at));
  const keys = (event: KeyboardEvent) => {
    const isTyping = (event.target as Element).matches("input");
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    const by = { ArrowDown: 1, ArrowUp: -1, ...(isTyping ? {} : { PageDown: 12, PageUp: -12, End: Infinity, Home: -Infinity }) }[event.key];
    const isInList = (event.target as Element).matches(".ilist");
    // What is read scrolls by itself.
    if (by && (isTyping || isInList || (isNarrow && it.isOpen))) it.move(by);
    else if (event.key === "Enter" && (isTyping || isInList)) {
      if (it.browser?.rows[it.picked] && it.stepOf(it.picked).isAgent && isInList) enter(it.picked);
      else it.pick(it.picked);
    } else return;
    own.current!.dataset.keys = "";
    event.preventDefault();
  };
  return (
    <Leads.Provider value={it}>
      <div ref={own} className="in inspw" onKeyDown={keys} onPointerDown={() => delete own.current!.dataset.keys}>
        {browser ? (
          <>
            <Bar it={it} />
            <div className="ibd">
              {(!isNarrow || !it.isOpen) && <List it={it} enter={enter} />}
              {(!isNarrow || it.isOpen) && <Paper it={it} enter={enter} />}
            </div>
          </>
        ) : problem ? (
          <div className="page">
            <h2>{problem.message}</h2>
            {problem.hint && <p>{problem.hint}</p>}
            <button type="button" className="ch go" onClick={() => void it.read()}>Try again</button>
          </div>
        ) : <ComingRows label="Reading the session" as="stp" icon={14} end={56} style={{ flex: 1, padding: "52px 10px 0" }} rows={[180, 240, 150, 210, 130, 260, 170, 200]} />}
      </div>
    </Leads.Provider>
  );
}

function Bar({ it }: { it: Steps }) {
  const { took, cost } = it.sum;
  return (
    <div className="itb">
      <Segments label="Show">
        {it.views.map(({ name, count }, at) => (
          <button key={name} type="button" className={`sg ${it.view === at ? "on" : ""}`} aria-pressed={it.view === at} onClick={() => it.look(at)}>
            {name}<span className="vn">{count}</span>
          </button>
        ))}
      </Segments>
      <label className="well ifind">
        <Icon of="FIND" />
        <input type="text" data-find aria-label="Find in this session" placeholder="Find" value={it.typed} onChange={(event) => it.type(event.target.value)} />
      </label>
      <span style={{ flex: 1 }} />
      <Again it={it} />
      {took && <span className="isum hide-n">{took}</span>}
      {cost && <button type="button" className="tx t13 icx" title="What each step cost" onClick={() => it.lookAtCost()}>{cost}</button>}
    </div>
  );
}

/** The way to what happened since. It follows the conversation by itself, which can say something many times a second. */
function Again({ it }: { it: Steps }) {
  useStore(it.of.transcript);
  const { fresh } = it;
  if (!it.isAgain && !fresh && !it.problem) return null;
  const failed = it.problem?.message;
  return (
    <button type="button" className="ch lt inew" title={failed ?? "Read the session again"} disabled={it.isAgain} onClick={() => void it.read()}>
      <Arrows isReading={it.isAgain} />
      {failed ? "Read again" : `${fresh} new${it.isNarrow ? "" : fresh === 1 ? " step" : " steps"}`}
    </button>
  );
}

/** The columns of the table, as wide as the canvas has them. */
const COLUMNS = [["In", 40], ["Out", 40], ["Time", 58], ["Cost", 52]] as const;

function List({ it, enter }: { it: Steps; enter: (at: number) => void }) {
  const own = useRef<HTMLDivElement>(null);
  const { isTable, isWhole, sorted, steps } = it;
  const { tops, height } = useMemo(() => {
    let height = 0;
    const tops = steps.map((step) => {
      if (height && !sorted && begins(step)) height += GAP;
      height += ROW;
      return height - ROW;
    });
    return { tops, height };
  }, [steps, sorted]);
  const [view, setView] = useState({ top: it.top, height: 1200 });
  useLayoutEffect(() => {
    const box = own.current!;
    const see = () => {
      it.top = box.scrollTop;
      setView({ top: box.scrollTop, height: box.clientHeight });
    };
    box.scrollTop = it.top;
    see();
    const eye = new ResizeObserver(see);
    eye.observe(box);
    box.addEventListener("scroll", see, { passive: true });
    return () => {
      eye.disconnect();
      box.removeEventListener("scroll", see);
    };
  }, [it]);
  // Another list begins where it was left, or at its top.
  const list = `${it.level} ${it.view} ${it.typed} ${sorted}`;
  const at = steps.findIndex((step) => step.at === it.picked);
  const last = useRef({ list, at: -1, calls: -1 });
  useLayoutEffect(() => {
    const box = own.current!;
    const was = last.current;
    if (was.list !== list) box.scrollTop = it.top;
    if (at >= 0 && (was.list !== list || was.at !== at || was.calls !== it.calls)) {
      const top = tops[at]!;
      const isFar = top < box.scrollTop - ROW * 2 || top > box.scrollTop + box.clientHeight + ROW;
      if (isFar) box.scrollTop = top - box.clientHeight / 2;
      else if (top < box.scrollTop) box.scrollTop = top;
      else if (top + ROW > box.scrollTop + box.clientHeight) box.scrollTop = top + ROW - box.clientHeight;
    }
    last.current = { list, at, calls: it.calls };
  });

  const first = Math.max(0, placeIn(tops, view.top) - 8);
  const end = Math.min(steps.length, placeIn(tops, view.top + view.height) + 9);
  const rail = useMemo(() => (isWhole ? railOf(steps) : null), [steps, isWhole]);
  return (
    <div className="ilc">
      {isTable && (
        <div className="ihd">
          <span style={{ flex: 1 }} />
          {COLUMNS.map(([name, width]) => name === "Time" || name === "Cost" ? (
            <button
              key={name} type="button" className="tx ihs" aria-pressed={sorted === name} style={{ width }} onClick={() => it.sort(name)}
              title={sorted === name ? "In the order they ran" : name === "Time" ? "Slowest first" : "Most expensive first"}
            >{sorted === name && <Down />}{name}</button>
          ) : <span key={name} className="num" style={{ width }}>{name}</span>)}
        </div>
      )}
      <div
        ref={own} className="ilist scroll" role="listbox" aria-label="Steps" tabIndex={0}
        aria-activedescendant={at >= first && at < end ? `step ${it.picked}`.replace(" ", "-") : undefined}
      >
        {steps.length ? <div style={{ height }} /> : <p className="inone">No step matches.</p>}
        {steps.slice(first, end).map((step, n) => {
          const place = first + n;
          return (
            <Row
              key={step.at} step={step} top={tops[place]!} place={place} count={steps.length} isOn={step.at === it.picked} isTable={isTable} isPlain={isTable || it.isPermissions}
              rail={rail && place >= rail.from && place <= rail.to ? (place < rail.to ? "goes" : "ends") : null}
              pick={() => {
                it.pick(step.at);
                own.current?.focus({ preventScroll: true });
              }}
              enter={() => step.isAgent && enter(step.at)}
            />
          );
        })}
      </div>
    </div>
  );
}

const begins = (it: Step) => it.row.kind === "head" || it.isCompaction;
/** The last of `tops` that is not below `y`. */
function placeIn(tops: number[], y: number): number {
  let [low, high] = [0, tops.length];
  while (low < high) {
    const at = (low + high) >> 1;
    if (tops[at]! <= y) low = at + 1;
    else high = at;
  }
  return Math.max(0, low - 1);
}
/** The line beside what the model isn't sent any more, down to what took its place. */
function railOf(steps: Step[]) {
  const from = steps.findIndex((it) => it.row.faded);
  const to = steps.findLastIndex((it) => it.isCompaction);
  return from >= 0 && to > from ? { from, to } : null;
}

function Row({ step, top, place, count, isOn, isTable, isPlain, rail, pick, enter }: {
  step: Step; top: number; place: number; count: number; isOn: boolean; isTable: boolean; isPlain: boolean; rail: "goes" | "ends" | null; pick: () => void; enter: () => void;
}) {
  const { row, command, by, flag } = step;
  const isHead = row.kind === "head";
  const name = [
    "row stp", isOn ? "on" : "", isHead ? "hd" : row.under != null && !isPlain ? "stp2" : "", step.isCompaction ? "cpt" : "",
    row.faded && !isPlain ? "past" : "", rail ? "rl" : "", rail === "goes" && step.isCompaction ? "goes" : "",
  ].join(" ");
  return (
    <div className={name} id={`step-${step.at}`} role="option" aria-selected={isOn} aria-posinset={place + 1} aria-setsize={count} style={{ top }} onClick={pick} onDoubleClick={enter}>
      <Glyph step={step} />
      {command !== null ? <code className="cut icm" style={{ flex: 1 }}>{spelled(command.replace(/\s*\n\s*/g, " "))}</code> : <span className="cut" style={{ flex: 1 }}>{spelled(step.text)}</span>}
      {by ? <span className="iby" style={{ color: by.tone === "warn" || by.tone === "alert" ? toneOf(by.tone) : "var(--dim)" }}>{by.text}</span> : flag && <span className="ifl" style={{ color: toneOf(flag.tone) }}>{spelled(flag.text ?? "")}</span>}
      {command !== null ? null : isTable ? <Figures values={[step.sent, step.got, step.took, step.cost]} /> : step.size ? <span className="num">{step.size}</span> : row.kind !== "whole" && !isHead && <Spent step={step} />}
    </div>
  );
}
const Glyph = ({ step: { row } }: { step: Step }) => <span className="gl" aria-hidden style={{ color: colorOf(row.mark) }}>{glyphOf(row.mark)}</span>;
const Figures = ({ values }: { values: string[] }) => <>{values.map((it, at) => <span key={at} className="num" style={{ width: COLUMNS[at]![1], flex: "none" }}>{it}</span>)}</>;
const Spent = ({ step }: { step: Step }) => <><span className="num" style={{ whiteSpace: "nowrap" }}>{step.took}</span><span className="num" style={{ width: 52, flex: "none" }}>{step.cost}</span></>;
const Down = () => (
  <svg aria-hidden width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" style={{ flex: "none" }}><path d="M8 3v10M4 9l4 4l4 -4" /></svg>
);

function Paper({ it, enter }: { it: Steps; enter: (at: number) => void }) {
  const { shown, isNarrow } = it;
  const [isRaw, setRaw] = useState(false);
  const isBehind = !shown || shown.at !== it.picked || shown.form !== it.form;
  const at = shown?.at ?? it.picked;
  const step = it.stepOf(at);
  const read = (sheet: Servo.Sheet) => {
    const parts = it.sheet(at, sheet);
    return parts instanceof Problem ? null : parts;
  };
  const failed = shown && it.sheet(at, shown.form);
  const isBody = shown?.form === "request_body" || shown?.form === "records" || (shown?.form === "review" && isRaw);
  const sheet = shown?.form === "review" && isRaw ? "review_body" : shown?.form;
  const parts = sheet && read(sheet);
  const body = useMemo(() => (isBody && parts ? bodyOf(parts) : null), [isBody, parts]);
  const [isCopied, copy] = useCopy(() => body ?? "");
  const details = useMemo(() => {
    const parts = it.sheet(at, "details");
    return parts && !(parts instanceof Problem) ? detailsOf(parts) : null;
  }, [it, at, it.version]);
  const steps = isNarrow ? it.steps : [];
  const place = steps.findIndex((one) => one.at === it.picked);
  return (
    <div className="paper ipp">
      <div className="iph">
        <div>
          {isNarrow && <button type="button" className="ch lt ibk" onClick={() => it.showList()}><Icon of="BACK" />Steps</button>}
          <h2 className="cut">{spelled(step.text)}</h2>
          <span style={{ flex: 1 }} />
          <span className="num">{step.row.at}</span>
          {isNarrow && (
            <span style={{ display: "flex", gap: 2, marginRight: -6 }}>
              <button type="button" className="ib sm" aria-label="Previous step" title="Previous step  ↑" disabled={place <= 0} onClick={() => it.move(-1)}><Ui of="chevron-up" size={15} /></button>
              <button type="button" className="ib sm" aria-label="Next step" title="Next step  ↓" disabled={place >= steps.length - 1} onClick={() => it.move(1)}><Ui of="chevron-down" size={15} /></button>
            </span>
          )}
        </div>
        <div>
          <Segments label="Detail">
            {it.forms.map((form) => (
              <button key={form} type="button" className={`sg ${it.form === form ? "on" : ""}`} aria-pressed={it.form === form} onClick={() => it.show(form)}>{NAMES[form]}</button>
            ))}
          </Segments>
          <span style={{ flex: 1 }} />
          {step.isAgent && <button type="button" className="ch lt" onClick={() => enter(at)}>Go into this agent</button>}
          {body !== null && <button type="button" className="ch lt" onClick={copy}>{isCopied ? "Copied" : "Copy"}</button>}
        </div>
      </div>
      {/* Each step and each form begins at its top. */}
      <div key={`${at} ${shown?.form}`} className="scroll ipb" tabIndex={-1}>
        {isBehind && !shown && <ComingText label="Reading the step" className="skn" />}
        {details?.gone && (
          <div className="ign">
            <span style={{ flex: 1, minWidth: 0 }}>The model isn’t sent this step any more. {details.gone.text}</span>
            <button type="button" className="ch lt" onClick={() => it.lead(details.gone!.row)}>{details.gone.text.startsWith("A summary") ? "Show the summary" : "Show where"}</button>
          </div>
        )}
        {failed instanceof Problem ? <p className="dim">{failed.message}</p>
        : shown?.form === "details" ? details && <Details it={details} step={step} />
        : shown?.form === "request" ? <Request parts={parts ?? []} />
        : shown?.form === "review" ? <Review it={it} at={at} isRaw={isRaw} setRaw={setRaw} raw={body} />
        : shown && <Body parts={parts ?? []} text={body} note={shown.form === "records" ? "The exact lines of the log behind this step" : "Built again from the log, and it matches the hash recorded when it was sent"} />}
      </div>
    </div>
  );
}

/** The exact text of a form that is code. */
function bodyOf(parts: Servo.PagePart[]): string | null {
  const texts = parts.flatMap((it) => (it.type === "output" ? [it.text] : it.type === "record" && it.json ? [it.json] : []));
  return texts.length ? texts.join("\n") : null;
}

function Details({ it, step }: { it: ReturnType<typeof detailsOf>; step: Step }) {
  const facts: Servo.PagePartField[] = [
    ...(step.isCompaction ? [["Took", step.took], ["Cost", step.cost]].filter(([, value]) => value).map(([name, value]): Servo.PagePartField => ({ type: "field", name: name!, value: value!, tone: "prose" })) : []),
    ...it.facts,
  ];
  return (
    <>
      <Facts of={facts} />
      {it.sections.map((one, at) => <Part key={at} it={one} />)}
    </>
  );
}

const Facts = ({ of }: { of: Servo.PagePartField[] }) => of.length ? (
  <dl className="ifc">
    {of.map((it, at) => <div key={at} className={it.value.length > 56 ? "w4" : it.value.length > 20 ? "w2" : ""}><dt>{spelled(it.name)}</dt><dd>{spelled(it.value)}</dd></div>)}
  </dl>
) : null;

/** Some parts under their heading. Those of a review have an answer before each question. */
function Part({ it: { head, parts } }: { it: Section }) {
  const isReview = parts.some((it) => it.type === "field" && it.name === "Reviewer");
  const tone = head?.tone === "warn" || head?.tone === "alert" ? toneOf(head.tone) : null;
  const groups: Servo.PagePart[][] = [];
  const kindOf = (it: Servo.PagePart) => (it.type === "field" || it.type === "bar" ? it.type : it.type === "link" && it.row != null ? "step" : it.type === "fold" ? "fold" : null);
  for (const it of parts) {
    const last = groups.at(-1);
    if (last && kindOf(it) && kindOf(last[0]!) === kindOf(it)) last.push(it);
    else groups.push([it]);
  }
  return (
    <section>
      {head && <h3 style={tone ? { color: tone } : {}}>{spelled(head.text)}{head.note && <span>{spelled(head.note)}</span>}</h3>}
      {groups.map((group, at) => {
        const [first] = group;
        switch (kindOf(first!)) {
          case "field": {
            const fields = group as Servo.PagePartField[];
            return isReview ? (
              <dl key={at} className="irv">
                {fields.flatMap((it, n) => [
                  <dt key={`${n} t`} style={{ color: it.tone === "warn" || it.tone === "alert" ? toneOf(it.tone) : "var(--ink)" }}>{spelled(it.name)}</dt>, <dd key={n}>{spelled(it.value)}</dd>,
                ])}
              </dl>
            ) : <Facts key={at} of={fields} />;
          }
          case "step": return <Ways key={at} links={group as Servo.PagePartLink[]} />;
          case "fold": return <Folds key={at} sent={(group as Servo.PagePartFold[]).map(sentOf)} />;
          case "bar": return <PageParts key={at} parts={group} />;
          default: return <Words key={at} it={first!} />;
        }
      })}
    </section>
  );
}

/** Steps that this one leads to, as they stand in the list. */
function Ways({ links }: { links: Servo.PagePartLink[] }) {
  const all = useContext(Leads);
  return (
    <div className="isl" style={{ gap: 1 }}>
      {links.map((it, at) => {
        const step = all.browser?.rows[it.row!] && all.stepOf(it.row!);
        const go = () => all.lead(it.row!, it.sheet && it.sheet in NAMES ? (it.sheet as Form) : null);
        const isNamed = step && it.text.includes(step.row.text.slice(0, 12));
        return (
          <button key={at} type="button" className="row stp" onClick={go}>
            {step && <Glyph step={step} />}
            <span className="cut" style={{ flex: 1 }}>{spelled(isNamed ? step.text : it.text.trim().replace(/ {2,}/g, "  "))}</span>
            {step && isNamed && <Spent step={step} />}
          </button>
        );
      })}
    </div>
  );
}

function Words({ it }: { it: Servo.PagePart }): ReactNode {
  switch (it.type) {
    case "text": return it.language ? <pre className="well">{spelled(it.text)}</pre> : it.text.trim() ? <p>{spelled(it.text.trim())}</p> : null;
    case "note": return <p className="dim">{spelled(it.text)}</p>;
    case "command": return <pre className="well">{spelled(it.text)}</pre>;
    case "output": return it.text.trim() ? <pre className="well">{spelled(output(it.text.replace(/\n$/, "")))}</pre> : null;
    default: return <PageParts parts={[it]} />;
  }
}

/** What went to a model, a line for each message, which opens. */
const Folds = ({ sent }: { sent: Sent[] }) => <div className="isl">{sent.map((it, at) => <Message key={at} it={it} />)}</div>;

function Message({ it }: { it: Sent }) {
  const [isOpen, setOpen] = useState(it.isOpen);
  return (
    <div>
      <button type="button" className="row stp" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>
        <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span>
        {it.role && <span className="irole" style={{ color: `var(${it.tone})` }}>{it.role}</span>}
        <span className="cut" style={{ flex: 1 }}>{spelled(it.head)}{it.about && <span style={{ color: "var(--dim)", marginLeft: 10 }}>{spelled(it.about)}</span>}</span>
        {it.isNew && <span className="new">New</span>}
        <span className="num" style={{ whiteSpace: "nowrap" }}>{it.size}</span>
      </button>
      {isOpen && <Inside parts={it.parts} />}
    </div>
  );
}
function Inside({ parts }: { parts: Servo.PagePart[] }) {
  const folds = parts.filter((it) => it.type === "fold");
  return (
    <div className="iin">
      {parts.map((it, at) =>
        it.type === "fold" ? it === folds[0] && <Folds key={at} sent={folds.map(sentOf)} />
        : it.type === "text" || it.type === "output" || it.type === "command" ? <pre key={at} className="well">{spelled(output(it.text.trim()))}</pre>
        : <Part key={at} it={{ head: null, parts: [it] }} />)}
    </div>
  );
}

function Request({ parts }: { parts: Servo.PagePart[] }) {
  const sections = useMemo(() => sectionsOf(parts), [parts]);
  const folds = parts.filter((it) => it.type === "fold");
  // The messages are what it is about. How large each part was comes after them.
  const rest = sections.map((it) => ({ ...it, parts: it.parts.filter((one) => one.type !== "fold") })).filter((it) => it.parts.length);
  const about = rest.filter((it) => !it.head);
  return (
    <>
      {folds.length > 0 && <Folds sent={folds.map(sentOf)} />}
      {rest.filter((it) => it.head).map((it, at) => <Part key={at} it={it} />)}
      {about.map((it, at) => <Part key={at} it={it} />)}
    </>
  );
}

function Review({ it, at, isRaw, setRaw, raw }: { it: Steps; at: number; isRaw: boolean; setRaw: (is: boolean) => void; raw: string | null }) {
  const [parts, body, details] = (["review", "review_body", "details"] as const).map((sheet) => it.sheet(at, sheet));
  const { model, notes, sent } = useMemo(() => reviewOf(Array.isArray(parts) ? parts : []), [parts]);
  const verdict = useMemo(() => (Array.isArray(details) ? verdictOf(details) : null), [details]);
  const how = `${model ? ` by ${model}` : ""}${verdict?.took ? ` in ${verdict.took}` : ""}`;
  return (
    <>
      <div className="ick" style={{ color: "var(--ink)" }}>
        {verdict?.is === "allowed" ? <Check /> : <span className="gl" aria-hidden style={{ color: "var(--need)" }}>▲</span>}
        <span className="cut" style={{ flex: 1, color: "var(--dim)" }}>{verdict?.is === "allowed" ? `Allowed${how}` : verdict?.is === "held" ? `Held back${how}` : `${verdict?.said ?? "Reviewed"}${verdict?.took ? ` in ${verdict.took}` : ""}`}</span>
        {body && (
          <Segments label="What it was sent">
            {[["Readable", false], ["Raw", true]].map(([name, is]) => (
              <button key={String(name)} type="button" className={`sg ${isRaw === is ? "on" : ""}`} aria-pressed={isRaw === is} onClick={() => setRaw(!!is)}>{name}</button>
            ))}
          </Segments>
        )}
      </div>
      {isRaw && body ? <Body parts={Array.isArray(body) ? body : []} text={raw} note={null} /> : (
        <>
          {sent.length > 0 && <div style={{ marginTop: -8 }}><Folds sent={sent} /></div>}
          {notes.map((note, at) => <p key={at} className="dim">{note}</p>)}
        </>
      )}
    </>
  );
}

const Check = () => <span style={{ display: "flex", flex: "none", color: "var(--ok)" }}><Icon of="CHECK" /></span>;

/** JSON as it was sent or kept, or why there is none. */
function Body({ parts, text, note }: { parts: Servo.PagePart[]; text: string | null; note: string | null }) {
  const lines = useMemo(() => (text === null ? [] : jsonLines(text)), [text]);
  const [most, setMost] = useState(LINES);
  const end = useRef<HTMLDivElement>(null);
  const hasMore = most < lines.length;
  useEffect(() => {
    if (!hasMore) return;
    const eye = new IntersectionObserver(([it]) => it?.isIntersecting && setMost((most) => most + LINES), { root: end.current!.closest(".scroll"), rootMargin: "1200px" });
    eye.observe(end.current!);
    return () => eye.disconnect();
  }, [hasMore, most]);
  if (text === null) return <>{parts.map((it, at) => (it.type === "note" ? <p key={at} className="dim">{spelled(it.text)}</p> : null))}{!parts.length && <p className="dim">The log has no lines for this step.</p>}</>;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      {note && <span className="ick"><Check />{note}</span>}
      <div className="ijs">
        {lines.slice(0, most).map((line, at) => (
          <div key={at} className="ln wrap">
            <span className="n">{at + 1}</span><span className="k" />
            <span>{line.map((it, n) => <span key={n} style={it.color ? { color: `var(${it.color})` } : {}}>{spelled(it.text)}</span>)}</span>
          </div>
        ))}
        <div ref={end} />
      </div>
    </div>
  );
}
