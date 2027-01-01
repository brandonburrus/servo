import { useMemo } from "react";
import type * as Servo from "servo-protocol";
import { type Part, type Sizes, drawn } from "../model/flow-drawing";
import type { Sign } from "../model/flow-run";
import { spelled } from "../model/seen";
import { Icon, Line, Ui } from "./icons";

const KINDS: Record<string, React.ComponentProps<typeof Ui>["of"]> = { agent: "diamond", command: "terminal", ask: "message-circle-question-mark" };
export const KindIcon = ({ of, size = 14 }: { of: Servo.WorkflowStepKind; size?: number }) => <Ui of={KINDS[of] ?? "layers"} size={size} />;

/** The class of a sign. `off` is taken: it hides what has it. */
export const signClass = (of: Sign | undefined) => (of === "off" ? "unrun" : of ?? "");

/** How a step stands. */
export const Dot = ({ of }: { of: Sign }) => (
  <span className={`fl-dot ${signClass(of)}`}>
    {of === "live" ? <Icon of="SPIN" /> : of === "ok" ? <Icon of="CHECK" /> : of === "bad" ? <Icon of="CROSS" /> : of === "need" ? <i className="dot" /> : of === "off" ? <Line d="M4 8h8" size={14} /> : <i className="fl-o" />}
  </span>
);

/** The steps of a workflow as boxes with arrows between them. With `pick` each can be chosen. */
export function FlowDiagram({ parts, sizes, isSmall = false, chosen, pick }: { parts: Part[]; sizes: Sizes; isSmall?: boolean; chosen?: string | null; pick?: (id: string) => void }) {
  const it = useMemo(() => drawn(parts, sizes), [parts, sizes]);
  return (
    <div className="fl-dia" style={{ width: it.width, height: it.height }} {...(pick ? {} : { role: "img", "aria-label": `Its steps: ${it.boxes.map(({ box }) => spelled(box.name)).join(", ")}` })}>
      <svg aria-hidden width={it.width} height={it.height} style={{ position: "absolute", inset: 0 }}>
        {it.arrows.map((one, n) => <g key={n}><path d={one.line} className={`fl-e ${one.isDone ? "on" : ""}`} /><path d={one.head} className={`fl-a ${one.isDone ? "on" : ""}`} /></g>)}
      </svg>
      {it.groups.map((one, n) => <div key={n} className="fl-g" style={one.at}><span className="cut"><b>{spelled(one.name)}</b> {spelled(one.note)}</span></div>)}
      {it.boxes.map(({ box, at }, n) => {
        const { sign, id } = box;
        const isOn = !!chosen && (id === chosen || !!box.also?.includes(chosen));
        const inside = (
          <>
            {sign ? <Dot of={sign} /> : <span className="fl-dot"><KindIcon of={box.kind} /></span>}
            <span className="at-nm"><b className="cut">{spelled(box.name)}</b>{!isSmall && box.note && <small className="cut">{spelled(box.note)}</small>}</span>
          </>
        );
        const name = `fl-nd ${signClass(sign)} ${isOn ? "on" : ""}`;
        const title = spelled([box.name, box.note].filter(Boolean).join(", "));
        return pick && id
          ? <button key={n} type="button" className={name} style={at} title={title} aria-pressed={isOn} onClick={() => pick(id)}>{inside}</button>
          : <div key={n} className={name} style={at} title={title}>{inside}</div>;
      })}
    </div>
  );
}
