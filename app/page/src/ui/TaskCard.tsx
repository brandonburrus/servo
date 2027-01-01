import { useMemo, useState } from "react";
import type * as Servo from "servo-protocol";
import { flowTitle } from "../model/flows";
import { spelled } from "../model/seen";
import { type Given, toldIn } from "../model/told";
import { lined } from "../model/words";
import { Icon } from "./icons";
import { FlowIcon } from "./OwnPages";
import { Pane, useCopy } from "./Parts";
import { Rich } from "./Rich";

/** What an agent of a workflow was told: its task, and what it was given for it, which opens. */
export function ToldText({ text, most }: { text: string; most: number }) {
  const { words, given, after } = useMemo(() => toldIn(text), [text]);
  return (
    <>
      {words && <div className="fl-tx"><Pane most={most} label="The task"><div><Rich text={words} /></div></Pane></div>}
      {given.map((it, n) => <GivenRow key={n} it={it} />)}
      {after && <div className="fl-tx fl-af"><Rich text={after} /></div>}
    </>
  );
}

function GivenRow({ it }: { it: Given }) {
  const [isOpen, setOpen] = useState(false);
  const brief = (it.fields ? it.fields.map(([, value]) => value).join(", ") : it.text).replaceAll(/\s+/gu, " ").slice(0, 200);
  return (
    <div className="fl-gv">
      <button type="button" className="row" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>
        <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span><b>{spelled(it.name)}</b>{!isOpen && <span className="cut">{spelled(brief)}</span>}
      </button>
      {isOpen && (
        <div className="fl-gx"><Pane most={320} label={spelled(it.name)}><div>
          {it.fields ? <dl>{it.fields.map(([name, value]) => <div key={name}><dt>{spelled(name)}</dt><dd><Rich text={lined(value)} /></dd></div>)}</dl> : <Rich text={lined(it.text)} />}
        </div></Pane></div>
      )}
    </div>
  );
}

/** The task of an agent that a workflow started, as the workflow's word and not the owner's. */
export function TaskCard({ info, block }: { info: Servo.AgentInfo; block: Servo.UserBlock & Servo.BlockCommon }) {
  const [isDone, copy] = useCopy(() => block.message);
  const step = info.step ?? info.label;
  return (
    <div className="mew" data-b={block.order}>
      <span className="mact"><button type="button" className="ib sm" data-tip="Copy" aria-label="Copy the task" onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button></span>
      <div className="mec">
        <section className="sym sy-flow fl-told" aria-label={`The task of ${spelled(step)}`}>
          <header><FlowIcon size={15} /><b className="cut">{spelled(step)}</b><span className="sys cut">{flowTitle(info.workflow!.name)}</span></header>
          <ToldText text={block.message} most={300} />
        </section>
      </div>
    </div>
  );
}
