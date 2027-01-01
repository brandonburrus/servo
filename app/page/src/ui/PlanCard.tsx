import type * as Servo from "servo-protocol";
import { useRef } from "react";
import type { Conversation } from "../model/conversation";
import { planLine } from "../model/review";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { Icon, Ui } from "./icons";
import { Grow } from "./Parts";
import { Line } from "./Rich";
import { Mark } from "./Tasks";

/** How the plan stands, beside the buttons of the workflow and the agents. */
export function PlanButton({ at }: { at: Conversation }) {
  const { plan, review, isWorking } = useStore(at);
  const waits = !!review || plan?.state === "waiting";
  const isOn = waits || !!plan;
  const now = { waits, isPlanning: plan?.state === "planning", done: plan?.done ?? 0, total: plan?.total ?? 0, failed: plan?.failed ?? 0 };
  // While it fades out it keeps its last words.
  const last = useRef<typeof now | null>(null);
  if (isOn) last.current = now;
  const it = last.current;
  if (!it) return null;
  return (
    <button type="button" className="glass agents plan-chip" data-on={isOn} inert={!isOn} title="Show the plan" onClick={() => at.opensPlan()}>
      {it.waits ? <i className="dot" role="img" aria-label="Needs you" /> : <Ui of="list-todo" size={14} />}
      {it.waits ? <><b>Plan</b>Needs you</>
      : it.isPlanning ? <span className="tink">Planning</span>
      : <><b>Plan</b><span>{it.done} of {it.total}{it.failed > 0 && <>, <span className="bad">{it.failed} failed</span></>}</span></>}
      {!it.waits && isWorking && <Icon of="SPIN" />}
    </button>
  );
}

const DRAWN: Record<string, React.ComponentProps<typeof Ui>["of"]> = { approved: "circle-check", completed: "circle-check", not_enforced: "triangle-alert" };
const COLORS: Record<string, string> = { approved: "var(--ok)", completed: "var(--ok)", not_enforced: "var(--need)" };
/** How a task stands that a line is about, which is drawn as it is in the plan. */
const STANDS: Record<string, string> = { task_done: "done", task_failed: "failed", task_waits: "waiting", task_dropped: "dropped", task_added: "open", task_open: "open" };

/** What became of a plan. One that is proposed is a row that leads to it, as long as it can be read. */
export function PlanNote({ at, block, isOpen, press }: {
  at: Conversation; block: Servo.BlockCommon & Servo.NoteBlock;
  /** Whether its notes are shown, or null when it has none to open. */
  isOpen: boolean | null; press: () => void;
}) {
  useStore(at);
  const kind = block.plan!;
  const { head, about, rest, below } = planLine(block.text);
  if (kind === "proposed" && about) {
    const canOpen = !!at.plan && at.plan.state !== "planning" && at.plan.title === about;
    const inside = (
      <>
        <span className="ci"><Ui of="list-todo" size={17} color="var(--dim)" /></span>
        <b className="cut">{spelled(about)}</b><span className="cut">{spelled(rest)}</span>
        {canOpen && <span className="cgo"><Icon of="CHEV" /></span>}
      </>
    );
    return canOpen ? <button type="button" className="cvl" data-b={block.order} onClick={() => at.opensPlan()}>{inside}</button>
      : <div className="cvl" data-b={block.order}>{inside}</div>;
  }
  const icon = STANDS[kind] ? <Mark state={STANDS[kind]} size={15} /> : <span className="plm"><Ui of={DRAWN[kind] ?? "list-todo"} size={15} color={COLORS[kind] ?? "var(--dim)"} /></span>;
  const line = <>{head && <b>{spelled(head)} </b>}<Line text={about} />{rest && <span className="sm2">  {spelled(rest)}</span>}</>;
  return isOpen === null ? (
    <div className="plq" data-b={block.order}>
      {icon}<span>{line}{below && <span className={kind === "mode" ? "plw" : "plb"}>{spelled(below)}</span>}</span>
    </div>
  ) : (
    <div data-b={block.order}>
      <button type="button" className="plq" aria-expanded={isOpen} onClick={press}>{icon}<span>{line}<span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span></span></button>
      <Grow show={isOpen}><div className="plb">{spelled(below)}</div></Grow>
    </div>
  );
}
