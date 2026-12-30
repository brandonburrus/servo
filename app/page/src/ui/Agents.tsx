import type * as Servo from "servo-protocol";
import { useEffect, useRef } from "react";
import { type Conversation, isLive } from "../model/conversation";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { cost } from "../model/words";
import { ComingRows } from "./Coming";
import { Icon, Line } from "./icons";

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
  return (
    <div className="scroll" role="group" aria-label="Agents" style={{ margin: "2px 0 8px", padding: "0 8px", display: "flex", flexDirection: "column", flex: 1, minHeight: 0, overflow: "auto" }}>
      {at.agents.map((it) => (
        <button
          key={it.id} type="button" className={`row ${it.id === entered ? "cur" : ""}`} aria-current={it.id === entered || undefined}
          title={spelled(it.task)}
          onClick={() => {
            leaveWide();
            place.enter(it.id);
          }}
          style={{ display: "flex", flex: "none", gap: 10, padding: `9px 10px 9px ${10 + 24 * Math.min(it.depth - 1, 6)}px`, borderRadius: 10, width: "100%", boxSizing: "border-box" }}
        >
          <span style={{ height: 18, display: "flex", alignItems: "center" }}><Mark of={it} /></span>
          <span style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
            <span className="cut" style={{ lineHeight: "18px", fontWeight: 600 }}>{spelled(it.label)}</span>
            <span className="cut" style={{ fontSize: 12, lineHeight: "17px", color: "var(--dim)" }}>{spelled(doingOf(it))}</span>
          </span>
          <span style={{ fontSize: 12, lineHeight: "18px", color: "var(--dim)", fontVariantNumeric: "tabular-nums" }}>{agentCost(it)}</span>
          <span style={{ color: "var(--dim)", paddingTop: 2 }}><Icon of="CHEV" /></span>
        </button>
      ))}
    </div>
  );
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
    </button>
  );
}
