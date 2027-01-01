import type * as Servo from "servo-protocol";
import { useEffect, useRef } from "react";
import { type Conversation, isLive } from "../model/conversation";
import type { Place } from "../model/place";
import { groupsOf } from "../model/agents";
import { isLive as isAtWork, stateOf } from "../model/flow-run";
import { flowTitle } from "../model/flows";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { cost } from "../model/words";
import { ComingRows } from "./Coming";
import { Icon, Line } from "./icons";
import { FlowIcon } from "./OwnPages";

const STATES: Partial<Record<Servo.AgentState, string>> = {
  queued: "Waiting to start", running: "Working", finished: "Finished", failed: "Failed", limited: "Reached its limit", stopped: "Stopped", interrupted: "Interrupted",
};
const STOPPED = "M4 8h8";

/** What an agent does now, or how it ended. */
export const doingOf = (it: Servo.AgentInfo) =>
  it.state === "queued" ? "Waiting to start"
  : it.state === "running" ? it.activity || it.task
  : it.state === "finished" ? it.activity || it.task
  : [STATES[it.state] ?? it.state, it.reason].filter(Boolean).join(": ");

export const agentCost = (it: Servo.AgentInfo) => (it.cost_micros == null ? null : cost(it.cost_micros * 1e6));

export const Diamond = ({ label = "Agent", isDim = false }: { label?: string; isDim?: boolean }) => (
  <span className="dia2" role="img" aria-label={label} style={isDim ? { opacity: 0.5 } : {}}><Icon of="DIA" /></span>
);

function Mark({ of: { state } }: { of: Servo.AgentInfo }) {
  const label = STATES[state] ?? state;
  if (state === "running" || state === "queued") return <Diamond label={label} isDim={state === "queued"} />;
  return (
    <span role="img" aria-label={label} style={{ display: "flex", width: 13 }}>
      {state === "finished" ? <Icon of="CHECK" />
      : state === "failed" || state === "limited" ? <Icon of="CROSS" />
      : <Line d={STOPPED} size={14} stroke={1.9} color="var(--dim)" />}
    </span>
  );
}

/** The agents of a session as a tree. One opens in the place of the conversation. */
export function Agents({ at, place, isOpen, leaveWide }: { at: Conversation; place: Place; isOpen: boolean; leaveWide: () => void }) {
  useStore(at);
  useStore(place);
  // The agents are known only of a session that is open. When that fails, it says why, and is not tried again and again.
  const wasTried = useRef(false);
  useEffect(() => {
    if (isOpen && at.stage.is === "stored" && !wasTried.current) at.again();
    wasTried.current = isOpen;
  }, [at, isOpen]);
  const entered = place.agent?.inside?.id;
  if (!at.agents.length) {
    if (at.stage.is === "opening") return <ComingRows label="Reading the agents" as="prw" icon={14} style={{ padding: "2px 8px" }} rows={[[90, 200], [120, 160], [80, 220]]} />;
    return (
      <p className="none">
        {at.stage.is === "needs" ? "Answer Servo’s question first. The agents stand here after that." : "No agents in this session."}
      </p>
    );
  }
  const { flows, others } = groupsOf(at.agents);
  const row = (it: Servo.AgentInfo, from: number) => (
    <AgentRow
      key={it.id} it={it} indent={Math.min(it.depth - from, 6)} isHere={it.id === entered}
      open={() => {
        leaveWide();
        place.enter(it.id);
      }}
    />
  );
  return (
    <div className="scroll fl-ags" role="group" aria-label="Agents">
      {flows.map(({ of, all }) => (
        <section key={of.number} className="fl-ag" aria-label={flowTitle(of.name)}>
          <FlowHead of={of} all={all} at={at} place={place} isOpen={isOpen} />
          <div>{all.map((it) => row(it, 1))}</div>
        </section>
      ))}
      {others.length > 0 && (
        <section aria-label={flows.length ? "Other agents" : undefined}>
          {flows.length > 0 && <h3 className="ph">Other agents</h3>}
          {others.map((it) => row(it, 1))}
        </section>
      )}
    </div>
  );
}

function AgentRow({ it, indent, isHere, open }: { it: Servo.AgentInfo; indent: number; isHere: boolean; open: () => void }) {
  return (
    <button type="button" className={`row fl-ar ${isHere ? "cur" : ""}`} aria-current={isHere || undefined} title={spelled(it.task)} onClick={open} style={{ paddingLeft: 10 + 24 * indent }}>
      <span {...(isLive(it) ? {} : { "data-over": "" })} style={{ display: "flex", width: 14, justifyContent: "center" }}><Mark of={it} /></span>
      <span className="at-nm"><b className="cut">{spelled(it.label)}</b><small className="cut">{spelled(doingOf(it))}</small></span>
      <span className="num">{agentCost(it)}</span><span style={{ display: "flex", color: "var(--dim)" }}><Icon of="CHEV" /></span>
    </button>
  );
}

/** The workflow that the agents under it work for, which goes to its steps. */
function FlowHead({ of, all, at, place, isOpen }: { of: Servo.RunOfWorkflow; all: Servo.AgentInfo[]; at: Conversation; place: Place; isOpen: boolean }) {
  const flow = useStore(at.flow);
  useEffect(() => (isOpen ? flow.view() : undefined), [flow, isOpen]);
  // Only the newest run is shown with its steps.
  const run = flow.run?.number === of.number ? flow.run : null;
  const far = run && isAtWork(run) ? run.steps.find((it) => it.state === "running" && it.entries)?.entries : null;
  const says = far ? `${far.ended} of ${far.all}` : run ? stateOf(run).toLowerCase() : all.some(isLive) ? "working" : "ended";
  const sum = run?.cost_micros ?? all.reduce((sum, it) => sum + (it.cost_micros ?? 0), 0);
  const inside = (
    <>
      <FlowIcon size={16} /><b>{flowTitle(of.name)}</b><span className="cut">Workflow, {says}</span><span style={{ flex: 1 }} />
      <span className="num">{sum > 0 && cost(sum * 1e6)}</span>
    </>
  );
  const isNewest = !flow.run || flow.run.number === of.number;
  return isNewest
    ? <button type="button" className="row fl-agh" title="Show the workflow" onClick={() => place.toTab("Workflow")}>{inside}<span style={{ display: "flex", color: "var(--dim)" }}><Icon of="CHEV" /></span></button>
    : <div className="fl-agh" style={{ paddingRight: 34 }}>{inside}</div>;
}

/** How many agents work, for the tab. */
export const liveCount = (at: Conversation) => at.agents.filter(isLive).length;

/** Whether an agent waits for the owner's answer. */
export const isAgentAsking = (waiting: Servo.Block[]) => waiting.some((it) => "agent" in it && !!it.agent);

/** How many agents work, in the room over the message field, so that nothing moves when it comes and goes. */
export function AgentsButton({ at, place }: { at: Conversation; place: Place }) {
  useStore(at);
  const count = liveCount(at);
  // While it fades out it keeps its last number.
  const last = useRef(count);
  if (count) last.current = count;
  return (
    <button
      type="button" className="glass agents" data-on={count > 0} inert={!count} title="Show the agents"
      onClick={() => place.toTab("Agents")}
    >
      {isAgentAsking(at.transcript.waiting) ? <i className="dot" role="img" aria-label="Needs you" /> : <Diamond label="Working" />}
      <b>Agents</b>{last.current}
      {!isAgentAsking(at.transcript.waiting) && <Icon of="SPIN" />}
    </button>
  );
}
