import type * as Servo from "servo-protocol";
import { type ReactNode, useState } from "react";
import { DRAFT, type Draft, askedOf, onceAt } from "../model/automations";
import type { Desk } from "../model/desk";
import type { Place } from "../model/place";
import { short, spelled } from "../model/seen";
import { useStore } from "../model/store";
import { coming } from "../model/words";
import { Dialog } from "./Dialog";
import { Icon } from "./icons";
import { Wrong, once } from "./OwnPages";
import { Segments } from "./Segments";
import { isCommand, MACHINE } from "../model/system";

const BY: [Draft["by"], string][] = [["time", "At a time"], ["github", "On GitHub"], ["git", "New commits"], ["files", "Files change"]];
const REPEATS: [Draft["repeats"], string][] = [["hour", "Every hour"], ["day", "Every day"], ["weekdays", "Weekdays"], ["monday", "Every Monday"], ["once", "Once"]];
const EVENTS: [Servo.NewAutomationEvent, string][] = [
  ["ci_failed", "A check fails"], ["review_requested", "My review is asked for"], ["assigned", "Something is assigned to me"], ["labeled", "Something gets a label"], ["commented", "Somebody comments"],
];

/** Begin a message that has Servo write one, which it then asks to save. */
export const asksServo = (place: Place, text = "") => place.writes(`Make an automation: ${text}`);

export function NewAutomation({ desk, place }: { desk: Desk; place: Place }) {
  const { form } = useStore(desk.automations);
  return form && <Form {...{ desk, place, form }} />;
}

export function Row({ name, help, children }: { name: string; help?: string; children: ReactNode }) {
  return (
    <label className="gfl">
      <span style={{ flex: 1, minWidth: 0 }}><span className="gl1">{name}</span>{help && <span className="gl2">{help}</span>}</span>
      {children}
    </label>
  );
}
export function Choice<T extends string>({ value, of, label, pick }: { value: T; of: readonly (readonly [T, string])[]; label: string; pick: (value: T) => void }) {
  return (
    <span className="at-sel">
      <select aria-label={label} value={value} onChange={(event) => pick(event.target.value as T)}>{of.map(([id, name]) => <option key={id} value={id}>{name}</option>)}</select>
      <span aria-hidden><Icon of="CHEV" /></span>
    </span>
  );
}
export const Flip = ({ name, isOn, flip }: { name: string; isOn: boolean; flip: () => void }) => (
  <button type="button" role="switch" className={`sw2 ${isOn ? "on" : ""}`} aria-checked={isOn} aria-label={name} onClick={flip}><i /></button>
);

function Form({ desk, place, form }: { desk: Desk; place: Place; form: Partial<Draft> }) {
  const all = desk.automations;
  const { roots } = desk.own;
  const [it, setIt] = useState<Draft>(() => ({ ...DRAFT, root: place.folder ?? roots[0] ?? "", ...form }));
  const set = (more: Partial<Draft>) => setIt((was) => ({ ...was, ...more }));
  const close = () => all.fills(null);
  const asked = askedOf(it);
  const isReady = !!asked && !all.isSaving;
  const save = (on: boolean) => {
    if (asked && isReady) void all.create(asked, on).then((name) => name && place.toPage({ is: "automations", name }));
  };
  const text = (name: string, key: "label" | "branch" | "files" | "cost" | "time", more: React.ComponentProps<"input"> = {}) => (
    <input type="text" className="well gin" style={{ width: 130 }} spellCheck={false} aria-label={name} value={it[key]} onChange={(event) => set({ [key]: event.target.value })} {...more} />
  );
  const next = it.repeats === "once" ? onceAt(it.time) : null;
  const projects = (it.root && !roots.includes(it.root) ? [it.root, ...roots] : roots).map((root) => [root, desk.nameOf(root)] as const);
  return (
    <Dialog title="New automation" width={560} close={close}>
      <div className="fl-form at-form">
        <div className="scroll sbody" style={{ gap: 18 }}>
          <label className="fl-big">
            <span className="gl1">What should Servo do?</span>
            <textarea
              className="well garea" rows={3} data-first placeholder="Such as: tell me what changed overnight" value={it.task}
              onChange={(event) => set({ task: event.target.value })} onKeyDown={(event) => event.key === "Enter" && isCommand(event) && save(true)}
            />
          </label>
          <section aria-label="When">
            <div className="at-fh2">
              <span>When</span>
              <Segments label="What starts it">
                {BY.map(([id, name]) => <button key={id} type="button" className={`sg ${it.by === id ? "on" : ""}`} aria-pressed={it.by === id} onClick={() => set({ by: id })}>{name}</button>)}
              </Segments>
            </div>
            <div className="card2">
              {it.by === "time" ? (
                <>
                  <Row name="Repeats"><Choice label="Repeats" value={it.repeats} of={REPEATS} pick={(repeats) => set({ repeats })} /></Row>
                  {it.repeats !== "hour" && (
                    <Row name="Time" help={next ? `It runs ${coming(next.toISOString())}` : `Your ${MACHINE}’s time zone. If it slept, it runs once when it wakes`}>{text("Time", "time", { type: "time" })}</Row>
                  )}
                </>
              ) : it.by === "github" ? (
                <>
                  <Row name="Starts when" help="Servo looks every 5 minutes"><Choice label="Starts when" value={it.event} of={EVENTS} pick={(event) => set({ event })} /></Row>
                  {it.event === "labeled" && <Row name="Label">{text("Label", "label", { placeholder: "bug" })}</Row>}
                  {it.event !== "review_requested" && (
                    <Row name={it.event === "ci_failed" ? "Only my pull requests" : "Only what I opened"}><Flip name="Only mine" isOn={it.isMine} flip={() => set({ isMine: !it.isMine })} /></Row>
                  )}
                </>
              ) : it.by === "git" ? (
                <Row name="Branch" help="Starts when it has new commits">{text("Branch", "branch", { style: { width: 190 } })}</Row>
              ) : (
                <Row name="Files" help="Starts once they have been still for 10 seconds">{text("Files", "files", { placeholder: "docs/**, *.md", style: { width: 190 } })}</Row>
              )}
            </div>
          </section>
          <section aria-label="Where, and how much">
            <h3 className="at-fh2">Where, and how much</h3>
            <div className="card2">
              <Row name="Project" help={it.root ? spelled(short(it.root)) : "Open a project first"}>
                {projects.length > 0 && <Choice label="Project" value={it.root} of={projects} pick={(root) => set({ root })} />}
              </Row>
              <Row name="In a worktree of its own" help="Your files stay as they are while it works"><Flip name="In a worktree of its own" isOn={it.hasWorktree} flip={() => set({ hasWorktree: !it.hasWorktree })} /></Row>
              <Row name="One run may cost" help="It stops there">{text("One run may cost", "cost", { inputMode: "decimal" })}</Row>
            </div>
          </section>
          <p className="at-may">It may do what your rules allow. Anything else waits for your answer, up to 24 hours.</p>
          <Wrong of={all.formProblem} />
        </div>
        <div className="fl-ff">
          <button type="button" className="ch lt" onClick={once(() => { close(); asksServo(place, it.task.trim()); })}>Ask Servo instead</button>
          <span style={{ flex: 1 }} />
          <button type="button" className="ch lt" disabled={!isReady} onClick={once(() => save(false))}>Save, but leave it off</button>
          <button type="button" className="ch go" disabled={!isReady} onClick={once(() => save(true))}>{all.isSaving ? "Saving…" : "Save and turn on"}</button>
        </div>
      </div>
    </Dialog>
  );
}
