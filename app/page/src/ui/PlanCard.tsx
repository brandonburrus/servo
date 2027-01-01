import type * as Servo from "servo-protocol";
import type { Conversation } from "../model/conversation";
import { planLine, tasksIn } from "../model/review";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { Icon, Ui } from "./icons";
import { Line } from "./Rich";
import { Tasks } from "./Tasks";

/** Above the message field while a plan waits. */
export const PlanReady = ({ at }: { at: Conversation }) => (
  <section className="glass ask qlater" aria-label="A plan waits for you">
    <strong>{at.plan?.changed ? "The changed plan is ready" : "A plan is ready"}</strong>
    <button type="button" className="ch go" onClick={() => at.opensPlan()}>Review</button>
  </section>
);

/** Above the message field while a plan is worked on: the next task, or all of them. */
export function PlanCard({ at, plan }: { at: Conversation; plan: Servo.PlanFacts }) {
  const { tasks = [], done = 0, total = 0, failed = 0, title = "" } = plan;
  const isOpen = at.isPlanOpen;
  const next = tasksIn(tasks).find((it) => (it.state ?? "open") === "open");
  return (
    <section className="glass ask plc" aria-label="The plan that Servo works on">
      <button type="button" className="plh" aria-expanded={isOpen} onClick={() => at.foldsPlan()}>
        <strong className="cut">{isOpen || !next ? spelled(title) : <>Next: <Line text={next.words} /></>}</strong>
        <span className="sm2">{done} of {total}{failed > 0 && <b>, {failed} failed</b>}</span>
        <Ui of={isOpen ? "chevron-down" : "chevron-up"} size={14} color="var(--dim)" />
      </button>
      {isOpen && (
        <>
          <div className="scroll pll"><Tasks of={tasks} /></div>
          <div className="plo"><button type="button" className="tx tink" onClick={() => at.opensPlan()}>Read the plan</button></div>
        </>
      )}
    </section>
  );
}

const DRAWN: Record<string, React.ComponentProps<typeof Ui>["of"]> = {
  approved: "circle-check", completed: "circle-check", task_done: "circle-check", task_failed: "circle-x", task_dropped: "circle-minus", not_enforced: "triangle-alert",
};
const COLORS: Record<string, string> = { approved: "var(--ok)", completed: "var(--ok)", task_failed: "var(--bad)", not_enforced: "var(--need)" };

/** What became of a plan. One that is proposed is a row that leads to it, as long as it can be read. */
export function PlanNote({ at, block }: { at: Conversation; block: Servo.BlockCommon & Servo.NoteBlock }) {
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
  return (
    <div className="plq" data-b={block.order}>
      <span className="plm"><Ui of={DRAWN[kind] ?? "list-todo"} size={15} color={COLORS[kind] ?? "var(--dim)"} /></span>
      <span>
        {head && <b>{spelled(head)} </b>}<Line text={about} />{rest && <span className="sm2">  {spelled(rest)}</span>}
        {below && <span className={kind === "mode" ? "plw" : "plb"}>{spelled(below)}</span>}
      </span>
    </div>
  );
}
