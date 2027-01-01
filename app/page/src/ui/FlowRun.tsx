import type * as Servo from "servo-protocol";
import { useEffect, useMemo, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import { SIZES, briefOf, kindName, runOf, signName } from "../model/flow-drawing";
import { type Held, isShown, kindOf, tookOf } from "../model/rows";
import { type FlowRun, type Top, canResume, isLive, farOf, limitOf, micros, signOf, stateOf, topsOf } from "../model/flow-run";
import { flowTitle } from "../model/flows";
import type { Place } from "../model/place";
import { short, spelled } from "../model/seen";
import { useStore } from "../model/store";
import { clock, lined, sentence, took } from "../model/words";
import { useBelow } from "./below";
import { ComingText } from "./Coming";
import { Dot, FlowDiagram, KindIcon, signClass } from "./FlowDiagram";
import { Icon, SpaceIcon, WorkIcon } from "./icons";
import { FlowIcon, Used, Wrong, once } from "./OwnPages";
import { Rich } from "./Rich";
import { ToldText } from "./TaskCard";
import { useMenuKeys } from "./RowMenu";
import { Clock, isBad, nameOf } from "./Rows";

const costOf = (run: Servo.WorkflowRun) => (run.cost_micros == null ? "" : micros(run.cost_micros));

/** What a run says in the conversation: a card where the newest one began, and else a line. */
export function FlowNote({ at, block }: { at: Conversation; block: Servo.BlockCommon & Servo.NoteBlock }) {
  const flow = useStore(at.flow);
  const note = block.workflow!;
  const isNewest = note.is_start && note.run != null && note.run === (flow.run?.number ?? at.newestRun);
  if (isNewest) return <FlowCard at={at} name={note.name} />;
  const text = spelled(block.text);
  const name = spelled(note.name);
  const [before, ...after] = text.split(name);
  return (
    <div className={`fl-line ${note.is_wrong ? "bad" : ""}`} data-b={block.order}>
      <FlowIcon size={15} />
      <span>{after.length ? <>{before}<b className="fl-n">{name}</b>{after.join(name)}</> : text}</span>
    </div>
  );
}

function FlowCard({ at, name }: { at: Conversation; name: string }) {
  const { run } = useStore(at.flow);
  useStore(at);
  // One that is stored is only read when the owner wants to see it, since its session has to open for that.
  const isOpen = at.handle !== null;
  useEffect(() => (isOpen ? at.flow.view() : undefined), [at, isOpen]);
  const tops = useMemo(() => topsOf(run?.steps ?? []), [run]);
  return (
    <button type="button" className="fl-card" aria-label={`Show the workflow ${flowTitle(name)}`} onClick={() => at.showPanel(true, "Workflow")}>
      <span className="fl-ch">
        <FlowIcon /><b className="fl-n">{flowTitle(name)}</b><span className="cut">{run ? stateOf(run) : "See what it did"}</span><span style={{ flex: 1 }} />
        <span className="num">{run && costOf(run)}</span><Icon of="CHEV" />
      </span>
      {tops.length > 0 && <span className="fl-strip">{tops.map((it) => <Strip key={it.at} it={it} />)}</span>}
    </button>
  );
}

function Strip({ it: { step, sign, inside } }: { it: Top }) {
  const { entries } = step;
  const part = sign === "ok" || sign === "need" ? 1 : sign === "wait" || sign === "off" ? 0 : entries ? entries.ended / Math.max(1, entries.all) : 0.45;
  return (
    <span className={`${signClass(sign)} ${entries || inside.length > 2 ? "many" : ""}`}>
      <i><i style={{ width: `${part * 100}%` }} /></i>
      <span className="cut">{spelled(step.name)}{entries && <em>{entries.ended} of {entries.all}</em>}</span>
    </span>
  );
}

/** What runs, in the room over the message field, for as long as it does. */
export function FlowButton({ at, place }: { at: Conversation; place: Place }) {
  useStore(at);
  const now = at.activity?.workflow ?? null;
  // While it fades out it keeps its last words.
  const last = useRef(now);
  if (now) last.current = now;
  const it = last.current;
  return (
    <button type="button" className="glass agents" data-on={!!now} inert={!now} title="Show the workflow" onClick={() => place.toTab("Workflow")}>
      {it && (
        <>
          {it.at?.waits ? <i className="dot" role="img" aria-label="Needs you" /> : <FlowIcon size={14} />}
          <b>{flowTitle(it.name)}</b>{it.at?.waits ? "Needs you" : it.at ? farOf(spelled(it.at.step)) : "Getting ready"}
          {!it.at?.waits && <Icon of="SPIN" />}
        </>
      )}
    </button>
  );
}

/** The newest run in the side panel. In the whole window its steps are drawn, with the chosen one beside them. */
export function FlowPanel({ at, place, isOpen, isWide, open }: { open: (agent: string) => void; at: Conversation; place: Place; isOpen: boolean; isWide: boolean }) {
  const flow = useStore(at.flow);
  useEffect(() => (isOpen ? flow.view() : undefined), [flow, isOpen]);
  const { run, problem, refusal, busy } = flow;
  const parts = useMemo(() => (run ? (isWide ? runOf : briefOf)(run) : []), [run, isWide]);
  if (!run) return <div className="fl-run">{problem ? <Wrong of={problem} /> : <ComingText label="Reading the workflow" />}</div>;
  const most = run.limits.cost_micros;
  const cost = costOf(run);
  const { step } = flow;
  return (
    <div className={`fl-run ${isWide ? "wide" : ""}`}>
      <header className="fl-h">
        <b className="fl-n">{flowTitle(run.workflow)}</b><span className="cut">{stateOf(run)}</span><span style={{ flex: 1 }} />
        {run.can_save && !isLive(run) && <SaveButton at={at} place={place} flow={flow} />}
        {canResume(run) && <button type="button" className="ch lt" disabled={busy !== null} onClick={once(() => void flow.resume())}>Go on</button>}
        {(isLive(run) || canResume(run)) && <button type="button" className="ch lt" disabled={busy !== null} onClick={once(() => void flow.stop())}>Stop</button>}
      </header>
      <p className="fl-sum">
        <span>{clock(run.lasted_ms / 1000)}</span>{cost && <span>{cost}{most != null && ` of ${limitOf(most)}`}</span>}
        {most != null && <Used part={(run.cost_micros ?? 0) / Math.max(1, most)} label="Spent of its limit" />}
      </p>
      {run.reason && <p className="fl-sum">{spelled(sentence(run.reason))}</p>}
      <Wrong of={refusal ?? problem} />
      <div className="fl-body">
        {isWide ? (
          <>
            <div className="fl-pane scroll"><FlowDiagram parts={parts} sizes={SIZES.run} chosen={step?.id ?? null} pick={(id) => flow.choose(id)} /></div>
            {step && <Beside at={at} flow={flow} step={step} open={open} />}
          </>
        ) : (
          <div className="fl-thin">
            <Steps parts={parts} chosen={step?.id ?? null} pick={(id) => flow.choose(id)} />
            <Tree at={at} flow={flow} run={run} open={open} />
          </div>
        )}
      </div>
    </div>
  );
}

/** The diagram over the steps. Where it does not fit, the step that is looked at is in view. */
function Steps({ parts, chosen, pick }: { parts: ReturnType<typeof briefOf>; chosen: string | null; pick: (id: string) => void }) {
  const own = useRef<HTMLDivElement>(null);
  const key = parts.map((it) => ("box" in it ? it.box.sign : it.rows.map((row) => row.map((box) => box.sign).join("")).join())).join();
  useEffect(() => {
    const pane = own.current!;
    const box = pane.querySelector<HTMLElement>(".fl-nd.on") ?? pane.querySelector<HTMLElement>(".fl-nd.live");
    if (!box || pane.scrollWidth <= pane.clientWidth) return;
    const { left, right } = box.getBoundingClientRect();
    const room = pane.getBoundingClientRect();
    if (left < room.left || right > room.right) pane.scrollLeft += (left + right) / 2 - (room.left + room.right) / 2;
  }, [key, chosen]);
  return <div ref={own} className="fl-pane fl-small fl-go scroll"><FlowDiagram parts={parts} sizes={SIZES.card} isSmall chosen={chosen} pick={pick} /></div>;
}

/** Keeps a workflow that Servo wrote: for the project, or for its owner everywhere. A chat has no project to keep it in. */
function SaveButton({ at, place, flow }: { at: Conversation; place: Place; flow: FlowRun }) {
  const [isOpen, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  useBelow(isOpen, () => button.current, keys.ref);
  const space = place.desk.space(at.root);
  const close = () => setOpen(false);
  const pick = (global: boolean) => () => { close(); void flow.save(global); };
  return (
    <>
      <button
        ref={button} type="button" className="ch lt" disabled={flow.busy !== null} title={`Servo wrote this workflow for this session. Save it to use it again${at.isChat ? " in any project or chat" : ""}`}
        {...(at.isChat ? {} : { "aria-haspopup": "menu", "aria-expanded": isOpen })} onClick={once(() => (at.isChat ? void flow.save(true) : setOpen(!isOpen)))}
      >Save</button>
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed", zIndex: 4 }} onClick={close} />}
      {!at.isChat && (
        <div
          {...keys} className={`glass pop tr ${isOpen ? "on" : ""}`} role="menu" aria-label="Save the workflow" inert={!isOpen}
          style={{ position: "absolute", top: 0, left: 0, width: 290, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 5, outline: "none" }}
        >
          <button type="button" className="opt fl-to" role="menuitem" onClick={pick(false)}>
            <SpaceIcon icon={space.icon ?? null} color={null} size={15} />
            <span className="at-nm"><span>This project</span><small className="cut">{spelled(short(at.root))}/.servo/workflows</small></span>
          </button>
          <button type="button" className="opt fl-to" role="menuitem" onClick={pick(true)}>
            <SpaceIcon icon="user" color={null} size={15} />
            <span className="at-nm"><span>Only for you</span><small className="cut">~/.servo/workflows, for every project</small></span>
          </button>
        </div>
      )}
    </>
  );
}

/** One row of the tree: a step, or an entry with the step of it that is at work. */
interface Line { key: string; name: string; note: string; end: string; isInside: boolean; step: Servo.RunStep }

function linesOf(run: Servo.WorkflowRun): Line[] {
  const time = (it: Servo.RunStep) => it.started_at_ms == null ? "" : it.ended_at_ms != null ? shortly(it.ended_at_ms - it.started_at_ms) : clock((Date.now() - it.started_at_ms) / 1000);
  const line = (step: Servo.RunStep, key: string, isInside: boolean, more: Partial<Line> = {}): Line => ({
    key, step, isInside, name: step.many ? `${step.many} more` : step.name, note: step.says ?? (signOf(step) === "wait" ? step.kind === "ask" ? "Asks you before it goes on" : "" : step.needs_repair ? "Failed" : ""), end: time(step), ...more,
  });
  return topsOf(run.steps).flatMap(({ step, inside, sign, at }) => {
    const { entries } = step;
    const top = line(step, `${at}`, false, entries ? { end: `${entries.ended} of ${entries.all}`, note: step.says ?? "" } : {});
    if (!entries) return [top, ...inside.map((it, n) => line(it, `${at} ${n}`, true, it.input ? { note: it.input } : {}))];
    // One row for each entry, which shows the step that it is at.
    const rows: { of: Servo.RunStep; steps: Servo.RunStep[] }[] = [];
    for (const it of inside) if (it.depth === step.depth + 1) rows.push({ of: it, steps: [] });
    else rows.at(-1)?.steps.push(it);
    return [{ ...top, step: { ...step, state: sign === "bad" ? "failed" : step.state } }, ...rows.map(({ of, steps }, n) => {
      const own = steps.filter((it) => it.id != null);
      const now = own.find((it) => it.needs_repair) ?? own.findLast((it) => ["live", "need"].includes(signOf(it))) ?? own.find((it) => signOf(it) !== "ok") ?? own.at(-1) ?? of;
      const isOver = of.state === "finished";
      const sort = of.state === "left_out" ? "Left out" : now.needs_repair || now.state === "failed" ? `${now.name} failed` : isOver || signOf(of) === "wait" ? "" : now === of ? "" : now.name;
      return line(now === of ? of : { ...now, state: isOver ? "finished" : of.state === "left_out" ? "left_out" : now.state }, `${at} ${n}`, true, { name: of.many ? `${of.many} more` : of.input ?? of.name, note: sort, end: time(of) });
    })];
  });
}
const shortly = (ms: number) => (ms < 60_000 ? took(ms).replace(/\.\d+s$/u, "s") : clock(ms / 1000));

function Tree({ at, flow, run, open }: { open: (agent: string) => void; at: Conversation; flow: FlowRun; run: Servo.WorkflowRun }) {
  const chosen = flow.step?.id ?? null;
  return (
    <div className="fl-tree scroll">
      {linesOf(run).map(({ key, name, note, end, isInside, step }) => {
        const id = step.id ?? null;
        const isOn = id !== null && id === chosen;
        return (
          <div key={key} className={isInside ? "in1" : ""}>
            <button type="button" className={`row fl-r ${isOn ? "on" : ""}`} aria-expanded={id === null ? undefined : isOn} disabled={id === null} onClick={() => id && flow.choose(id, true)}>
              <Dot of={signOf(step)} /><b className="cut">{spelled(name)}</b><span className="cut">{spelled(sentence(note))}</span><span style={{ flex: 1 }} /><span className="num">{end}</span>
            </button>
            {isOn && <Look at={at} flow={flow} step={step} open={open} />}
          </div>
        );
      })}
    </div>
  );
}

/** So much of what an agent does is shown beside its step. */
const LATELY = 6;
const isDoing = ({ block }: Held) => isShown(block) && (block.kind === "reply" || kindOf(block) !== null);

/** What the agent of a step did last, as its own conversation has it, and what it does now. */
function Lately({ at, agent: id }: { at: Conversation; agent: string }) {
  const agent = useStore(at.agent(id)!);
  const transcript = useStore(agent.transcript);
  useEffect(() => at.watches(agent), [at, agent]);
  const all = transcript.loaded.filter(isDoing);
  if (!all.length) return agent.isLoaded ? <div className="paper"><span className="dim">Nothing to see yet.</span></div> : <ComingText label="Reading what it does" lines={3} />;
  return (
    <div className="paper fl-now">
      {all.slice(-LATELY).map(({ block }) => {
        if (block.kind === "reply") return <div key={block.id} className="fl-says"><Rich text={block.markdown} isLive={block.state === "live"} /></div>;
        const isLive = block.state === "live";
        const took = tookOf(block);
        return (
          <div key={block.id} className={`fl-did ${isLive ? "on" : isBad(block) ? "bad" : ""}`} title={block.kind === "command" ? spelled(block.command) : undefined}>
            {isLive ? <Icon of="SPIN" /> : <WorkIcon kind={kindOf(block)!} />}
            <span className="cut">{isLive && block.kind === "thought" ? "Thinking" : nameOf(block)}</span>
            {isLive ? <Clock since={block.at} /> : took !== null && <span className="t">{shortly(took)}</span>}
          </div>
        );
      })}
    </div>
  );
}

const Gave = ({ text }: { text: string }) => <Rich text={lined(text)} />;

/** What the step does now or did, and what the owner can do about it. */
function Look({ at, flow, step, open, isBeside = false }: { open: (agent: string) => void; at: Conversation; flow: FlowRun; step: Servo.RunStep; isBeside?: boolean }) {
  const id = step.id!;
  const known = flow.detail(id);
  const { busy } = flow;
  const isCode = step.kind === "command";
  const tail = known?.tail?.trimEnd();
  const isAtWork = signOf(step) === "live";
  const printed = isCode && [known?.line && `$ ${known.line}`, tail].filter(Boolean).join("\n");
  const gave = !isBeside && signOf(step) === "ok" ? known?.gave : null;
  const said = isCode ? printed && spelled(printed) : tail ? <Rich text={tail} isLive={isAtWork} /> : gave ? <Gave text={gave} /> : null;
  const waits = step.kind === "ask" && signOf(step) === "need" ? "Its question is above the message field. Your answer decides how it goes on." : signOf(step) === "wait" ? "Waits for the step before it." : null;
  const agent = step.agent ? at.agents.find((it) => it.id === step.agent) : null;
  return (
    <div className="fl-look">
      {agent && isAtWork && !isCode ? <Lately key={agent.id} at={at} agent={agent.id} /> : !known && !waits ? <ComingText label="Reading the step" lines={2} /> : isBeside && !said && !waits && known?.gave ? null : (
        <div className={`paper ${isCode ? "code" : ""}`}>
          {said || <span className="dim">{waits ?? (known?.why ? "It said nothing before it failed." : isAtWork ? "Nothing to see yet." : signOf(step) === "off" && !step.started_at_ms ? "It did not run." : "It said nothing.")}</span>}
        </div>
      )}
      {known?.why && <Wrong of={spelled(sentence(known.why))} />}
      {known?.branch && isBeside && <span className="sm2">Its commits are on {spelled(known.branch)}</span>}
      {(step.needs_repair || agent) && (
        <div className="askb">
          {step.needs_repair && (
            <>
              <button type="button" className="ch sml" disabled={busy !== null} onClick={once(() => void flow.repair(id, false))}>Run it again</button>
              <button type="button" className="ch sml" disabled={busy !== null} onClick={once(() => void flow.repair(id, true))}>Skip it</button>
            </>
          )}
          {agent && <button type="button" className="ch sml" onClick={() => open(agent.id)}>Open the agent</button>}
        </div>
      )}
    </div>
  );
}

function Beside({ at, flow, step, open }: { open: (agent: string) => void; at: Conversation; flow: FlowRun; step: Servo.RunStep }) {
  const known = step.id ? flow.detail(step.id) : null;
  return (
    <aside className="fl-side scroll" aria-label="The step">
      <h3><span className="fl-k"><KindIcon of={step.kind} size={16} /></span><span className="cut">{spelled(step.name)}{step.input ? `: ${spelled(step.input)}` : ""}</span></h3>
      <p className="fl-sum"><span>{kindName(step.kind)}, {signName(step).toLowerCase()}</span></p>
      <Look at={at} flow={flow} step={step} open={open} isBeside />
      {known?.task && <><h4>{step.kind === "ask" ? "What it asked" : "What it was told"}</h4><div className="fl-task fl-told"><ToldText text={step.kind === "ask" ? lined(known.task) : known.task} most={320} /></div></>}
      {known?.gave && <><h4>What it gave</h4><div className="fl-task"><Gave text={known.gave} /></div></>}
    </aside>
  );
}
