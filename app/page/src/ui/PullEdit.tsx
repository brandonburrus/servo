import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { MergeOptions as Options } from "../model/merging";
import { type Person, type PullMark, type Pulls, TURNS, type Turned, isPending, lookOf } from "../model/pulls";
import { spelled } from "../model/seen";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import { useBelow } from "./below";
import { Awaited, Bar, Coming, ComingRows, ComingText } from "./Coming";
import { Dialog } from "./Dialog";
import type icons from "../design/ui.json";
import { Icon, Ui } from "./icons";
import { Grow } from "./Parts";
import { Face, PullIcon, Said, Stands, nameOf } from "./PullParts";
import { Segments } from "./Segments";

/** What the owner changes about a pull request, and how one is made. */

/** Runs one thing at a time, and keeps why it did not work. */
function useDoing() {
  const [isBusy, setBusy] = useState(false);
  const [problem, setProblem] = useState<Problem | null>(null);
  const run = async (it: () => Promise<unknown>) => {
    setBusy(true);
    setProblem(null);
    try {
      await it();
      return true;
    } catch (error) {
      setProblem(Problem.of(error));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { isBusy, problem, run };
}

/** Why something did not work, in its place. */
const Why = ({ of: problem }: { of: Problem | null }) => problem && (
  <p className="pno" role="alert"><Ui of="triangle-alert" size={14} color="var(--need)" /><span>{spelled(problem.message)}{problem.hint ? `. ${spelled(problem.hint)}` : ""}</span></p>
);

/** A small window under its button, for one part of the pull request. */
function Pop({ name, close, className = "", style, under, children }: { under?: ((menu: HTMLElement) => Element | null) | undefined; name: string; close: () => void; className?: string; style?: React.CSSProperties; children: ReactNode }) {
  const own = useRef<HTMLDivElement>(null);
  useBelow(!!under, () => own.current && under?.(own.current), own);
  useEffect(() => (own.current!.querySelector("input") ?? own.current!).focus({ preventScroll: true }), []);
  return (
    <>
      <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={close} />
      <div
        ref={own} tabIndex={-1} className={`glass pop on ${className}`} role="group" aria-label={name} style={{ position: "absolute", borderRadius: 16, padding: 6, boxSizing: "border-box", zIndex: 6, outline: "none", ...style }}
        onKeyDown={(event) => {
          if (event.key !== "Escape") return;
          event.stopPropagation();
          close();
        }}
      >{children}</div>
    </>
  );
}

/** A list of which several can be ticked. `rows` are read when it opens. */
function Several({ name, find, rows, had, act, save, close }: {
  name: string; find: string; rows: () => Promise<{ id: string; icon: ReactNode; note?: string }[]>; had: string[]; act: (more: number) => string;
  save: (more: string[], less: string[]) => Promise<unknown>; close: () => void;
}) {
  const [on, setOn] = useState(had);
  const [typed, setTyped] = useState("");
  const [all, setAll] = useState<Awaited<ReturnType<typeof rows>> | null>(null);
  const reading = useDoing();
  const saving = useDoing();
  const read = () => void reading.run(async () => setAll(await rows()));
  useEffect(read, []);
  const [more, less] = [on.filter((it) => !had.includes(it)), had.filter((it) => !on.includes(it))];
  const found = all?.filter((it) => it.id.toLowerCase().includes(typed.trim().toLowerCase())) ?? [];
  return (
    <Pop name={name} close={close} className="tr pwho" style={{ top: 0, left: 0 }} under={(menu) => menu.closest("section")!.querySelector(".ped")}>
      <label className="well fldb"><Icon of="FINDT" /><input type="text" aria-label={find} placeholder={find} spellCheck={false} value={typed} onChange={(event) => setTyped(event.target.value)} /></label>
      <div className="scroll" style={{ maxHeight: 236, overflowY: "auto" }}>
        {found.map((it) => {
          const isOn = on.includes(it.id);
          return (
            <button key={it.id} type="button" className="opt pwr" role="checkbox" aria-label={spelled(it.id)} aria-checked={isOn} title={it.note} onClick={() => setOn(isOn ? on.filter((one) => one !== it.id) : [...on, it.id])}>
              <span className={`sbox ${isOn ? "on" : ""}`}>{isOn && <Icon of="TICK" />}</span>{it.icon}<span className="cut" style={{ flex: "0 1 auto" }}>{spelled(it.id)}</span>
              <span className="cut sm2" style={{ flex: 1, textAlign: "right" }}>{it.note}</span>
            </button>
          );
        })}
        {!all && !reading.problem && <ComingRows label="Reading them" as="opt pwr" icon={15} rows={[92, 70, 108, 84]} />}
        {all && !found.length && <p className="mnote" style={{ paddingTop: 6 }}>{all.length ? "Nothing is called that" : "There is nothing to choose from"}</p>}
        {reading.problem && <><Why of={reading.problem} /><button type="button" className="tx tink" onClick={read}>Try again</button></>}
      </div>
      <Why of={saving.problem} />
      <div className="pwf">
        <button type="button" className="ch sml" onClick={close}>Cancel</button>
        <button type="button" className="ch go" disabled={saving.isBusy || !(more.length || less.length)} onClick={() => void saving.run(() => save(more, less)).then((isDone) => isDone && close())}>{saving.isBusy ? "Saving" : act(more.length)}</button>
      </div>
    </Pop>
  );
}

export function Reviewers({ all, pull, me, people }: { all: Pulls; pull: Servo.Pull; me: string | null; people: Person[] }) {
  const [isOpen, setOpen] = useState(false);
  const { run, problem, isBusy } = useDoing();
  const { number, author, state } = pull.summary;
  const { asked } = pull;
  const gave = people.filter((one) => !asked.includes(one.who));
  const ask = isPending(state);
  return (
    <section style={{ position: "relative" }}>
      <h3>Reviewers</h3>
      <div>
        {gave.map((one) => (
          <span key={one.who} className="pper" title={`${nameOf(one.who, me)} ${one.says}`}>
            <Face who={one.who} /><span className="cut">{nameOf(one.who, me)}</span>{one.tone && <Stands is={one.tone} name={one.says} />}
            {ask && <button type="button" className="ib xs pag" disabled={isBusy} aria-label={`Ask ${spelled(one.who)} again`} title={`Ask ${spelled(one.who)} for another review`} onClick={() => void run(() => all.change(number, { ask: [one.who] }))}><Ui of="refresh-cw" size={12} /></button>}
          </span>
        ))}
        {asked.map((who) => <span key={who} className="pper" title={`${nameOf(who, me)} was asked`}><Face who={who} /><span className="cut">{nameOf(who, me)}</span><Stands is="wait" name="Was asked" /></span>)}
        {!gave.length && !asked.length && <span style={{ color: "var(--dim)" }}>Nobody yet</span>}
        <Why of={problem} />
      </div>
      {ask && <button type="button" className={`ib xs ped ${isOpen ? "on" : ""}`} aria-label="Ask for reviews" title="Ask for reviews" aria-expanded={isOpen} onClick={() => setOpen(true)}><Icon of="PLUS" /></button>}
      {isOpen && (
        <Several
          name="Ask for reviews" find="Find a person" had={asked} close={() => setOpen(false)}
          rows={async () => {
            // Teams that were asked are no people, and stay in the list to be taken back.
            const { people: known } = await all.choices();
            return [...new Set([...asked, ...known])].filter((who) => who !== author && !gave.some((one) => one.who === who)).map((who) => ({ id: who, icon: <Face who={who} /> }));
          }}
          save={(more, less) => all.change(number, { ask: more, unask: less })}
          act={(more) => (more ? `Request ${more === 1 ? "review" : `${more} reviews`}` : "Save")}
        />
      )}
    </section>
  );
}

const Dot = ({ color }: { color: string | null | undefined }) => <i className="pld" style={{ background: /^[0-9a-f]{6}$/i.test(color ?? "") ? `#${color}` : "var(--dim)" }} />;

export function Labels({ all, pull }: { all: Pulls; pull: Servo.Pull }) {
  const [isOpen, setOpen] = useState(false);
  const { labels, summary: { number } } = pull;
  return (
    <section style={{ position: "relative" }}>
      <h3>Labels</h3>
      <div>
        {labels.map((one) => <span key={one.name} className="plab" title={one.about ? spelled(one.about) : undefined}><Dot color={one.color} />{spelled(one.name)}</span>)}
        {!labels.length && <span style={{ color: "var(--dim)" }}>None yet</span>}
      </div>
      <button type="button" className={`ib xs ped ${isOpen ? "on" : ""}`} aria-label="Change labels" title="Change labels" aria-expanded={isOpen} onClick={() => setOpen(true)}><Icon of="PLUS" /></button>
      {isOpen && (
        <Several
          name="Labels" find="Find a label" had={labels.map((one) => one.name)} close={() => setOpen(false)} act={() => "Save"}
          rows={async () => (await all.choices()).labels.map((it) => ({ id: it.name, icon: <Dot color={it.color} />, note: spelled(it.about ?? "") }))}
          save={(more, less) => all.change(number, { label: more, unlabel: less })}
        />
      )}
    </section>
  );
}

/** What the pull request says about itself, which can be changed in its place. */
export function Description({ all, pull, head }: { all: Pulls; pull: Servo.Pull; head: ReactNode }) {
  const saving = useDoing();
  const { number, url } = pull.summary;
  const { text, cut: isCut = false } = pull.text;
  const [draft, setDraft] = useState<string | null>(null);
  /** What the draft began with, which is what GitHub must still have when it is saved. */
  const [was, setWas] = useState("");
  const [isShown, setShown] = useState(false);
  const own = useRef<HTMLTextAreaElement>(null);
  const isEditing = draft !== null;
  useEffect(() => {
    if (!isEditing || isShown) return;
    const box = own.current!;
    box.focus({ preventScroll: true });
    box.setSelectionRange(box.value.length, box.value.length);
  }, [isEditing, isShown]);
  const save = () => {
    if (saving.isBusy || draft === was) return;
    void saving.run(() => all.change(number, { text: { text: draft!, was } })).then((isDone) => isDone && setDraft(null));
  };
  return (
    <article className="pcard rev">
      <header className="rvh">
        {head}
        {isEditing ? (
          <Segments label="Show the description as" className="pvw">
            {([["Write", "pencil", !isShown], ["Preview", "eye", isShown]] as const).map(([name, icon, isOn]) => (
              <button key={name} type="button" className={`sg ${isOn ? "on" : ""}`} aria-label={name} title={name} aria-pressed={isOn} onClick={() => setShown(name === "Preview")}><Ui of={icon} size={14} stroke={1.4} /></button>
            ))}
          </Segments>
        ) : !isCut && <button type="button" className="ib sm" aria-label="Edit the description" title="Edit the description" onClick={() => { setShown(false); setWas(text); setDraft(text); }}><Ui of="pencil" size={14} /></button>}
      </header>
      {isEditing && !isShown ? (
        <textarea
          ref={own} className="well pdt" aria-label="Description" value={draft} spellCheck onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && event.metaKey) save();
            else if (event.key === "Escape") { event.stopPropagation(); if (draft === was) setDraft(null); }
          }}
        />
      ) : (draft ?? text).trim() ? <Said text={draft ?? text} isCut={!isEditing && isCut} url={url} /> : <p style={{ color: "var(--dim)" }}>No description.</p>}
      {isEditing && saving.problem && <div style={{ padding: "0 12px" }}><Why of={saving.problem} /></div>}
      {isEditing && (
        <div className="pdf">
          <span className="sm2" style={{ flex: 1 }}>Markdown works here</span>
          <button type="button" className="ch sml" onClick={() => setDraft(null)}>Cancel</button>
          <button type="button" className="ch go" disabled={saving.isBusy || draft === was} title="Save  ⌘↩" onClick={save}>{saving.isBusy ? "Saving" : "Save"}</button>
        </div>
      )}
    </article>
  );
}

/** How many lines of a log stand under its check. */
const LINES = 16;

/** What test runners and compilers write where something went wrong. */
const WRONG = /\bFAILED\b|panicked at|^(?:error(?:\[\w+\])?|Error):/;

function Lines({ lines, bad, from = 0 }: { lines: string[]; bad: number | null; from?: number }) {
  return <>{lines.map((line, n) => <span key={n} className={n + from === bad || WRONG.test(line) ? "lbad" : ""}>{spelled(line) || " "}{"\n"}</span>)}</>;
}

/** What went wrong in a check, under its row. */
export function WhyFailed({ all, number, check, job, ask }: { all: Pulls; number: number; check: Servo.PullCheck; job: number; ask: ReactNode }) {
  const [isWhole, setWhole] = useState(false);
  const [isAgain, setAgain] = useState(false);
  const [log, setLog] = useState<Servo.CheckLog | null>(null);
  const reading = useDoing();
  const rerun = useDoing();
  const read = () => void reading.run(async () => setLog(await all.log(job)));
  useEffect(read, [job]);
  const lines = log ? log.text.replace(/\n$/, "").split("\n") : [];
  const bad = log?.failed_line ?? null;
  // The line that says what failed is in view, with what leads to it.
  const last = bad === null ? lines.length : Math.min(lines.length, bad + 4);
  const first = Math.max(0, last - LINES);
  const name = spelled(check.name);
  return (
    <div className="pwy">
      {reading.problem ? <><Why of={reading.problem} /><button type="button" className="tx tink" style={{ justifySelf: "start" }} onClick={read}>Try again</button></>
      : !log ? <ComingText label="Reading the log" />
      : (
        <>
          <p><b>{log.step ? `The step “${spelled(log.step)}” failed` : "This check failed"}</b></p>
          {log.text.trim() ? <pre className="scroll" tabIndex={0} aria-label={`The log of ${name} where it failed`}><Lines lines={lines.slice(first, last)} bad={bad} from={first} /></pre> : <p className="sm2">It wrote no log.</p>}
        </>
      )}
      <Why of={rerun.problem} />
      <div className="pwb">
        {ask}
        <button type="button" className="ch sml" disabled={isAgain || rerun.isBusy} onClick={() => void rerun.run(() => all.rerun(number, job)).then(setAgain)}>{isAgain ? "Runs again" : "Run again"}</button>
        <span style={{ flex: 1 }} />
        {log && log.text.trim() && <button type="button" className="tx" onClick={() => setWhole(true)}>Whole log</button>}
      </div>
      {isWhole && log && (
        <Dialog title={log.step ? `${name} · ${spelled(log.step)}` : name} width={860} close={() => setWhole(false)}>
          {log.cut && <p className="mnote">The beginning is missing. GitHub has all of it.</p>}
          <pre className="paper scroll pwl"><Lines lines={lines} bad={bad} /></pre>
        </Dialog>
      )}
    </div>
  );
}

const Switch = ({ name, isOn, flip, isBusy = false }: { name: string; isOn: boolean; flip: () => void; isBusy?: boolean }) => (
  <button type="button" role="switch" disabled={isBusy} className={`sw2 ssw ${isOn ? "on" : ""}`} aria-checked={isOn} aria-label={name} onClick={flip}><i /></button>
);

/** What Auto-Merge looks after, and how it ends. */
function MergeOptions({ options, set, isDraft = false }: { options: Options; set: (it: Options) => void; isDraft?: boolean }) {
  const row = (key: "ci" | "comments" | "conflicts" | "reply" | "resolve", name: string, note?: string, isIn = false) => (
    <div className={`amr ${isIn ? "in" : ""}`}>
      <span style={{ flex: 1, minWidth: 0 }}>{name}{note && <span className="ds">{note}</span>}</span>
      <Switch name={name} isOn={options[key]} flip={() => set({ ...options, [key]: !options[key] })} />
    </div>
  );
  const says = { none: "Servo tells you when it is ready, and you merge.", ask: "Servo asks you before it merges.", auto: "Servo merges as soon as nothing is in the way." }[options.merge as "ask"];
  return (
    <div className="amo">
      <h4>Servo looks after</h4>
      {row("ci", "Failed checks")}
      {row("conflicts", "Conflicts", "And a branch that is out of date")}
      {row("comments", "Review comments")}
      <Grow show={options.comments}>{row("reply", "Reply to them", "In your name", true)}{row("resolve", "Resolve what is done", undefined, true)}</Grow>
      <h4>When it is ready</h4>
      <Segments label="When it is ready">
        {([["none", "Tell me"], ["ask", "Ask me"], ["auto", "Merge"]] as const).map(([id, name]) => <button key={id} type="button" className={`sg ${options.merge === id ? "on" : ""}`} aria-pressed={options.merge === id} onClick={() => set({ ...options, merge: id })}>{name}</button>)}
      </Segments>
      <p className="ds" style={{ marginTop: 6 }}>{isDraft ? "A draft is looked after too, and never merged." : says}</p>
    </div>
  );
}

/** Auto-Merge with its switch, what it does, and what the owner has to know before it goes on. */
function Merge({ at, number, isDraft, says }: { at: Conversation; number: number; isDraft: boolean; says?: string }) {
  const it = useStore(at.merging);
  const isOn = it.isOn(number);
  return (
    <>
      <div className="amr amh">
        <Ui of="auto-merge" size={16} color={isOn ? "var(--ok)" : "var(--dim)"} />
        <span style={{ flex: 1, minWidth: 0 }}><b>Auto-Merge</b><span className="ds">{says ?? "Servo looks after it until it can merge"}</span></span>
        <Switch name="Auto-Merge" isOn={isOn} isBusy={it.isTurning(number)} flip={() => void it.turn(number, !isOn)} />
      </div>
      <Agree at={at} number={number} />
      <Grow show={isOn}><Chosen at={at} number={number} isDraft={isDraft} /></Grow>
    </>
  );
}

/** What the owner says yes to before Auto-Merge goes on. */
function Agree({ at, number }: { at: Conversation; number: number }) {
  const it = useStore(at.merging);
  if (it.asks?.number !== number) return null;
  const { all } = it.asks;
  return (
    <div className="pagr" role="group" aria-label="Before Auto-Merge goes on">
      {all.map((one) => <p key={one} className="pno"><Ui of="triangle-alert" size={14} color="var(--need)" /><span>{spelled(one)}</span></p>)}
      <div className="pwf">
        <button type="button" className="ch sml" onClick={() => it.put((one) => (one.asks = null))}>Leave it off</button>
        <button type="button" className="ch go" onClick={() => void it.turn(number, true, all)}>Turn it on</button>
      </div>
    </div>
  );
}

function Chosen({ at, number, isDraft }: { at: Conversation; number: number; isDraft: boolean }) {
  const it = useStore(at.merging);
  return (
    <>
      <MergeOptions options={it.optionsOf(number)} set={(to) => it.set(number, to)} isDraft={isDraft} />
      {!it.isUsual(number) && <button type="button" className="tx tink amu" onClick={() => void it.keep(number)}>Use these from now on</button>}
    </>
  );
}

const Wheel = () => <Icon of="SPIN" />;

const nameFor = (isDraft: boolean) => (isDraft ? "Create draft PR" : "Create PR");
const iconFor = (isDraft: boolean) => (isDraft ? "git-pull-request-draft" : "git-pull-request-create");

/** At the top right of the page: creates the session's pull request, and sets Auto-Merge once there is one. */
export function PullButton({ at, pull }: { at: Conversation; pull: PullMark | null }) {
  const it = useStore(at.merging);
  const [isOpen, setOpen] = useState(false);
  if (at.isNew || at.inside || (pull ? !at.merge : !at.branch)) return null;
  const isOn = it.isOn(pull?.number ?? 0);
  if (!pull && it.isMaking) return <span className="pbn glass pbw" role="status"><Wheel />Creating PR</span>;
  // Without work of its own there is nothing to open one for.
  if (!pull && !it.hasWork) return null;
  const toggle = () => {
    if (!isOpen) void at.readMerge();
    setOpen(!isOpen);
  };
  return (
    <span className="pbh">
      {pull ? (
        <span className="pbn glass">
          <button type="button" aria-expanded={isOpen} title={isOn ? "Auto-Merge is on" : "Auto-Merge is off"} onClick={toggle}>
            <Ui of="auto-merge" size={14} color={isOn ? "var(--ok)" : "var(--dim)"} />Auto-Merge<Icon of="DOWN" />
          </button>
        </span>
      ) : (
        <span className="pbn go">
          <button type="button" onClick={() => { setOpen(false); void it.make(); }}><Ui of={isOn ? "auto-merge" : iconFor(it.isDraft)} size={14} />{nameFor(it.isDraft)}</button>
          <button type="button" aria-label="How to create it" title="How to create it" aria-expanded={isOpen} onClick={toggle}><Icon of="DOWN" /></button>
        </span>
      )}
      {isOpen && <PullOptions at={at} pull={pull} close={() => setOpen(false)} style={{ top: "calc(100% + 6px)", right: 0 }} />}
    </span>
  );
}

/** How the pull request is created, or what Auto-Merge does with it. */
export function PullOptions({ at, pull, close, style, under }: { at: Conversation; pull: PullMark | null; close: () => void; style?: React.CSSProperties; under?: () => Element | null }) {
  const it = useStore(at.merging);
  const ready = useDoing();
  const number = pull?.number ?? 0;
  const isOn = it.isOn(number);
  const isDraft = pull ? pull.state === "draft" : it.isDraft;
  return (
    <Pop name={pull ? "Auto-Merge" : "Create a pull request"} close={close} className="tr pbp" under={under} style={{ width: 332, ...(under ? { top: 0, left: 0 } : style) }}>
      <div className="scroll pbs">
        {pull ? (
          isDraft && (
            <>
              <button type="button" className="opt" disabled={ready.isBusy} onClick={() => void ready.run(() => at.repository.turn(number, "open"))}><Ui of="eye" size={15} color="var(--dim)" />Mark as ready for review</button>
              <Why of={ready.problem} />
            </>
          )
        ) : (
          <div className="amr amh">
            <Ui of="git-pull-request-draft" size={16} color="var(--dim)" />
            <span style={{ flex: 1, minWidth: 0 }}><b>Draft first</b><span className="ds">Nobody is asked to review it yet</span></span>
            <Switch name="Draft first" isOn={isDraft} flip={() => it.put((one) => (one.isDraft = !isDraft))} />
          </div>
        )}
        {(!pull || isDraft) && <div className="sepl" />}
        {pull && !at.merge ? <div className="amr amh"><Bar w={180} /></div> : <Merge at={at} number={number} isDraft={isDraft} {...(isOn && pull ? { says: spelled(at.mergeOf(number)?.on?.paused ?? at.mergeOf(number)?.says ?? "") } : {})} />}
      </div>
      {!pull && (
        <>
        <div className="sepl" />
        <div className="pwf pbf">
          <span className="sm2" style={{ flex: 1 }}>Servo commits, pushes, and writes the title and text.</span>
          <button type="button" className="ch go" onClick={() => { close(); void it.make(); }}>{nameFor(isDraft)}</button>
        </div>
        </>
      )}
    </Pop>
  );
}

const TURNING: Record<Turned, string> = { draft: "Making it a draft", open: "Opening", closed: "Closing" };

/** The state of a pull request. Until it is merged, its menu makes it a draft, open, or closed. */
export function StateChip({ all, number, state, isMerging }: { all: Pulls; number: number; state: Servo.PullState; isMerging: boolean }) {
  const [isOpen, setOpen] = useState(false);
  const [to, setTo] = useState<Turned | null>(null);
  const turning = useDoing();
  const { icon, color, name } = lookOf(state, isMerging);
  const style = { "--c": color } as React.CSSProperties;
  const own = <><Ui of={icon} size={14} />{name.split(",")[0]}</>;
  if (!TURNS.some((it) => it === state)) return <span className="pst" style={style}>{own}</span>;
  const turn = (it: Turned) => {
    setOpen(false);
    if (it === state) return;
    setTo(it);
    void turning.run(() => all.turn(number, it)).finally(() => setTo(null));
  };
  return (
    <>
      <span className="psh">
        <button type="button" className="pst" style={style} aria-label={`${name.split(",")[0]}, change the state`} title="Change the state" aria-expanded={isOpen} disabled={!!to} onClick={() => setOpen(!isOpen)}>
          {to ? <><Ui of={icon} size={14} /><Awaited>{TURNING[to]}</Awaited></> : <>{own}<Icon of="DOWN" /></>}
        </button>
        {isOpen && (
          <Pop name="State of the pull request" close={() => setOpen(false)} className="tr" style={{ top: "calc(100% + 6px)", left: 0, width: 168 }}>
            {TURNS.map((it) => {
              const look = lookOf(it);
              return (
                <button key={it} type="button" className="opt" aria-pressed={it === state} onClick={() => turn(it)}>
                  <Ui of={look.icon} size={14} color={look.color} /><span style={{ flex: 1 }}>{look.name}</span>{it === state && <Icon of="TICK" />}
                </button>
              );
            })}
          </Pop>
        )}
      </span>
      <Why of={turning.problem} />
    </>
  );
}

/** In the menu of the branch: the session's pull request with its Auto-Merge, or creating one, with Auto-Merge or without. */
export function PullRows({ at, here, isSeeking, close }: { at: Conversation; here: PullMark | null; isSeeking: boolean; close: () => void }) {
  const own = usePullHere(at);
  const it = useStore(at.merging);
  const pull = own?.pull ?? here;
  // Of a branch that has an open one, whoever made it, nobody can create another.
  const offer = own && !own.pull && !(here && isPending(here.state)) ? own : null;
  const number = pull && isPending(pull.state) && (own?.pull || at.mergeOf(pull.number)) ? pull.number : undefined;
  const shows = (one: PullMark) => () => {
    close();
    at.pulls.show(one.number);
    at.showPanel(true, "Pull requests");
  };
  const makes = (isOn: boolean) => () => {
    close();
    it.put((one) => (one.isOnAtOnce = isOn));
    void it.make();
  };
  const isOn = number !== undefined && it.isOn(number);
  return (
    <>
      {pull && (
        <button type="button" className="opt" title={spelled(pull.title)} onClick={shows(pull)}>
          <PullIcon of={pull} isMerging={!!at.mergeOf(pull.number)?.on} size={14} />
          <span className="cut" style={{ flex: 1 }}>Pull request {pull.number}, {lookOf(pull.state).name.toLowerCase()}</span>
        </button>
      )}
      {number !== undefined && at.merge && (
        <>
          <div className="opt pmr">
            <Ui of="auto-merge" size={14} color={isOn ? "var(--ok)" : "var(--dim)"} />
            <span style={{ flex: 1 }}>Auto-Merge</span>
            <Switch name="Auto-Merge" isOn={isOn} isBusy={it.isTurning(number)} flip={() => void it.turn(number, !isOn)} />
          </div>
          <Agree at={at} number={number} />
        </>
      )}
      {!pull && !own && isSeeking && <Coming label="Looking for changes">{[72, 150].map((w) => <div key={w} className="opt"><Bar w={14} h={14} r={5} /><Bar w={w} /></div>)}</Coming>}
      {offer && (offer.isMaking ? <div className="opt" role="status"><Wheel />Creating PR</div> : (
        <>
          <button type="button" className="opt" onClick={makes(false)}><Ui of={offer.icon} size={14} color="var(--dim)" />{offer.name}</button>
          <button type="button" className="opt" onClick={makes(true)}><Ui of="auto-merge" size={14} color="var(--dim)" />{offer.name} with Auto-Merge</button>
        </>
      ))}
    </>
  );
}

/** What the menu above the conversation has for the session's pull request: how to create it, or to show the one that is there. */
export function usePullHere(at: Conversation): { pull: PullMark | null; isMaking: boolean; name: string; icon: keyof typeof icons; go: () => void } | null {
  useStore(at);
  useStore(at.repository);
  const it = useStore(at.merging);
  const pull = at.pull && isPending(at.pull.state) ? at.pull : null;
  if (!at.repository.isShown || at.isNew || at.inside || (!pull && !(at.branch && (it.hasWork || it.isMaking)))) return null;
  return pull ? {
    pull, isMaking: false, name: `Show pull request #${pull.number}`, icon: lookOf(pull.state).icon,
    go: () => {
      at.pulls.show(pull.number);
      at.showPanel(true, "Pull requests");
    },
  } : { pull, isMaking: it.isMaking, name: nameFor(it.isDraft), icon: iconFor(it.isDraft), go: () => void it.make() };
}

/** Auto-Merge in the box about the merge, with the same options as at the top of the page. */
export function MergeRow({ at, number, isDraft }: { at: Conversation; number: number; isDraft: boolean }) {
  const it = useStore(at.merging);
  const [isOpen, setOpen] = useState(false);
  const [isBusy, setBusy] = useState(false);
  const merge = at.mergeOf(number);
  const on = merge?.on;
  const goesOn = () => {
    setBusy(true);
    void at.setsMerge(number, "continue").finally(() => setBusy(false));
  };
  return (
    <div className="gate am amg">
      <div className="amt">
        <span className="mk1" style={{ color: on ? "var(--ok)" : "var(--dim)" }}>{on?.paused ? <Ui of="hand" size={14} color="var(--need)" /> : on?.working ? <Wheel /> : <Ui of="auto-merge" size={14} />}</span>
        <span style={{ flex: 1, minWidth: 0 }}><b>{on?.paused ? "Auto-Merge waits for you" : on ? "Auto-Merge is on" : "Auto-Merge is off"}</b><span className="gs">{on ? spelled(on.paused ?? merge.says) : "Servo can look after it until it can merge"}</span></span>
        {on?.paused && <button type="button" className="ch sml" disabled={isBusy} onClick={goesOn}>Continue</button>}
        {on && <button type="button" className="tx" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>Options<span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span></button>}
        <Switch name="Auto-Merge" isOn={!!on} isBusy={it.isTurning(number)} flip={() => { setOpen(!on); void it.turn(number, !on); }} />
      </div>
      <Agree at={at} number={number} />
      <Grow show={!!on && isOpen}><Chosen at={at} number={number} isDraft={isDraft} /></Grow>
    </div>
  );
}
