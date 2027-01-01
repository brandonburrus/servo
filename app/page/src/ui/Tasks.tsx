import type * as Servo from "servo-protocol";
import { Fragment } from "react";
import { spelled } from "../model/seen";
import { Line } from "./Rich";
import { Ui } from "./icons";

const STATES: Record<string, string> = { open: "To do", done: "Done", failed: "Failed", waiting: "Waiting", dropped: "Dropped" };

/** How a task stands. */
export const Mark = ({ state, size = 17 }: { state: string; size?: number }) => (
  <span className={`tkm ${state}`} role="img" aria-label={STATES[state] ?? STATES.open}>
    {state === "done" ? <Ui of="circle-check" size={size} /> : state === "failed" ? <Ui of="circle-x" size={size} /> : state === "dropped" ? <Ui of="circle-minus" size={size} />
    : <i />}
  </span>
);

/** The tasks of a plan. A line joins one to what comes after it, and a frame is around those that can be done in any order. */
export const Tasks = ({ of, isTop = true }: { of: Servo.PlanItem[]; isTop?: boolean }) => (
  <ul className={`tasks ${isTop ? "" : "under"} ${of[0]?.type === "any_order" ? "gf" : ""}`}>
    {of.map((it, n) => (
      <Fragment key={n}>
        {it.type === "task" ? <Task it={it} />
        : it.type === "any_order" && (
          <li className="gr">
            <div className="fr" role="group" aria-label="In any order"><ul className="tasks">{it.tasks.map((one) => <Task key={one.number} it={one} />)}</ul></div>
          </li>
        )}
      </Fragment>
    ))}
  </ul>
);

function Task({ it }: { it: Servo.PlanTask }) {
  const { state = "open", change, why, words, below } = it;
  const isPast = state === "done" || state === "dropped" || change === "removed";
  return (
    <li>
      <div className="tk">
        <Mark state={state} />
        <span className={isPast ? "dn" : ""}>
          {change === "removed" || state === "done" ? <del><Line text={words} /></del> : <Line text={words} />}
          {change && <em className={change === "new" ? "is-new" : ""}>{change === "new" ? "New" : "Removed"}</em>}
          {why && <em>{spelled(why)}</em>}
        </span>
      </div>
      {!!below?.length && <Tasks of={below} isTop={false} />}
    </li>
  );
}
