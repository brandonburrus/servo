import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import { SIZES, planOf } from "../model/flow-drawing";
import { limitOf, micros, tokens as tokensOf } from "../model/flow-run";
import { type FlowId, type Shelf, argsOf, flowId, flowTitle } from "../model/flows";
import type { Place } from "../model/place";
import { short, spelled } from "../model/seen";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import { ago, capital, clock, moment, sentence } from "../model/words";
import { ComingRows, ComingText } from "./Coming";
import { Dialog } from "./Dialog";
import { FlowDiagram, KindIcon } from "./FlowDiagram";
import { Icon, SpaceIcon } from "./icons";
import { type Fact, Facts, FlowIcon, Numbered, Page, Wrong, once } from "./OwnPages";
import { Segments } from "./Segments";

/** `$10, or after 2h`: what ends a run early. */
export function stopsAt({ cost_micros, tokens, requests, time_ms }: Servo.WorkflowLimits = {}): string | null {
  const all = [
    cost_micros != null && limitOf(cost_micros), tokens != null && tokensOf(tokens),
    requests != null && `${requests.toLocaleString("en-US")} requests`, time_ms != null && `after ${clock(time_ms / 1000).replace(/ 00[sm]$/u, "")}`,
  ].filter((it) => it !== false);
  return all.length ? all.join(", or ") : null;
}

export function Workflows({ desk, place, of }: { desk: Desk; place: Place; of: FlowId | null }) {
  const flows = useStore(desk.flows);
  useStore(desk);
  useEffect(() => void flows.read(), [flows]);
  if (of) return <One key={`${of.cwd} ${of.name}`} {...{ desk, place, of }} />;
  const make = () => place.writes("Write a workflow that ");
  return (
    <Page name="Workflows">
      <div className="at-top">
        <p className="at-lead">A plan that several agents carry out, step by step. Start one here, type its name after /, or ask Servo to use it.</p>
        <span style={{ flex: 1 }} /><button type="button" className="ch lt" onClick={make}>New workflow</button>
      </div>
      <Wrong of={flows.problem} />
      <Running desk={desk} place={place} />
      {!flows.all ? !flows.problem && <ComingRows label="Reading the workflows" as="skf" icon={17} end={60} rows={[[120, 260], [150, 230], [110, 280]]} />
      : flows.shelves.map((shelf) => <OneShelf key={shelf.cwd ?? ""} {...{ shelf, desk, place }} />)}
      {flows.all?.length === 0 && <p className="at-lead">You have none yet. Tell Servo what the steps are, and it writes one.</p>}
    </Page>
  );
}

/** Those that sessions here have at work. */
function Running({ desk, place }: { desk: Desk; place: Place }) {
  const all = desk.flowing;
  if (!all.length) return null;
  return (
    <section aria-label="Running">
      <h3 className="ph">Running</h3>
      {all.map((it) => <Now key={it.session} {...{ it, desk, place }} />)}
    </section>
  );
}
function Now({ it, desk, place }: { it: Conversation; desk: Desk; place: Place }) {
  const { run } = useStore(it.flow);
  useStore(it);
  useEffect(() => it.flow.view(), [it]);
  const now = it.activity?.workflow;
  if (!now) return null;
  const space = desk.space(it.root);
  return (
    <button type="button" className="card2 at-flow fl-now" onClick={() => { place.open(it.session!); it.showPanel(true, "Workflow"); }}>
      <span className="st">{now.at?.waits ? <i className="dot" /> : <Icon of="SPIN" />}</span><b>{flowTitle(now.name)}</b>
      <span className="cut">{now.at ? spelled(now.at.step) : "Getting ready"}</span><span style={{ flex: 1 }} />
      <span className="hw"><SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={14} /><span className="cut">{spelled(it.title ?? "New session")}</span></span>
      {run?.cost_micros != null && <span className="num">{micros(run.cost_micros)}</span>}<Icon of="CHEV" />
    </button>
  );
}

function OneShelf({ shelf: { cwd, all }, desk, place }: { shelf: Shelf; desk: Desk; place: Place }) {
  const name = cwd ? desk.nameOf(cwd) : "Yours";
  return (
    <section aria-label={name}>
      <h3 className="ph">{name} <span className="sm2" style={{ fontWeight: 400, marginLeft: 6 }}>{spelled(short(cwd ? `${cwd}/.servo/workflows` : "~/.servo/workflows"))}</span></h3>
      <div className="hrs">
        {all.map((it) => {
          const title = flowTitle(it.name);
          return (
            <div key={it.name} className="at-row fl-row">
              <button type="button" className="hop" aria-label={`Open ${title}`} onClick={() => place.toPage(pageOf(flowId(it)))} />
              <FlowIcon size={17} />
              <span className="at-nm"><b className="cut">{title}</b><small className="cut" title={it.about}>{spelled(sentence(it.about ?? ""))}</small></span>
              {it.trouble ? <span className="fl-st" style={{ color: "var(--bad)" }} title={it.trouble}><span className="cut2">{spelled(sentence(it.trouble))}</span></span>
              : <span className="fl-st">{(it.steps ?? []).map((step, n) => <span key={n}>{spelled(step)}</span>)}</span>}
              <span className="num" title="Last used">{it.used_at_ms != null && ago(it.used_at_ms)}</span>
              <button type="button" className="ch sml" disabled={!!it.trouble} onClick={() => desk.flows.starts(it)}>Start…</button>
            </div>
          );
        })}
      </div>
    </section>
  );
}
export const pageOf = ({ name, cwd }: FlowId) => ({ is: "workflows" as const, name, ...(cwd ? { cwd } : {}) });

const ENDED: Record<string, string> = { finished: "Finished", failed: "Failed", stopped: "Stopped", limited: "Reached its limit", interrupted: "Interrupted", running: "Working", preparing: "Getting ready", blocked: "Waits for you" };

function One({ desk, place, of }: { desk: Desk; place: Place; of: FlowId }) {
  const { flows } = desk;
  const [view, setView] = useState<"Steps" | "File">("Steps");
  useEffect(() => void flows.readOne(of), [flows, of.name, of.cwd]);
  const detail = flows.detail(of);
  const known = detail instanceof Problem ? null : detail;
  const it = known?.workflow ?? flows.all?.find((one) => one.name === of.name && (one.cwd ?? null) === of.cwd);
  const parts = useMemo(() => planOf(known?.plan ?? []), [known]);
  const title = flowTitle(of.name);
  const change = () => {
    const root = of.cwd ?? place.root;
    if (root) place.new(root);
    place.writes(`Change the workflow ${of.name}: `);
  };
  const { inputs = [], limits, folder } = it ?? {};
  const own = limits && stopsAt(limits);
  return (
    <Page name={title}>
      <header className="at-hd">
        <span className="at-hi" style={{ display: "flex", color: "var(--flow)" }}><FlowIcon size={20} /></span>
        <div style={{ flex: 1, minWidth: 0 }}><h2>{title}</h2><p>{spelled(sentence(it?.about ?? ""))}</p></div>
        <button type="button" className="ch" onClick={change}>Change…</button>
        <button type="button" className="ch go" disabled={!it || !!it.trouble} onClick={() => it && flows.starts(it)}>Start…</button>
      </header>
      {it?.trouble && <Wrong of={spelled(sentence(it.trouble))} />}
      {detail instanceof Problem ? <Wrong of={detail} /> : !known ? <ComingText label="Reading the workflow" /> : (
        <>
          {parts.length > 0 && <div className="fl-pane"><FlowDiagram parts={parts} sizes={SIZES.page} /></div>}
          <Segments label="Show" style={{ alignSelf: "flex-start" }}>
            {(["Steps", "File"] as const).map((name) => <button key={name} type="button" className={`sg ${view === name ? "on" : ""}`} aria-pressed={view === name} onClick={() => setView(name)}>{name}</button>)}
          </Segments>
          <div className="at-two">
            <div className="at-left">
              {view === "Steps" ? <div className="fl-steps">{(known.plan ?? []).map((step, n) => <Step key={n} it={step} />)}</div>
              : (known.files ?? []).map((file) => (
                <section key={file.name} aria-label={file.name}>
                  <h3 className="ph">{spelled(file.name)}</h3>
                  {file.text != null ? <Numbered text={file.text} language={file.name.endsWith(".md") ? "markdown" : file.name.split(".").at(-1)!} isWrapped /> : <Wrong of={spelled(sentence(file.trouble ?? "It can’t be shown"))} />}
                </section>
              ))}
            </div>
            <aside className="at-right">
              <Facts title="What it needs" all={inputs.length ? inputs.map((one): Fact => ({ name: capital(one.name), value: [one.about && sentence(one.about), one.default != null ? `${one.default} when left empty` : one.optional ? "Can be left empty" : ""].filter(Boolean).join(". ") || "A text" })) : [{ name: "Nothing", value: "It starts right away" }]} />
              {own && <Facts title="Limits" all={[{ name: "Stops at", value: sentence(own) }]} />}
              {folder && <Facts title="Where it is" all={[{ name: "Folder", value: short(folder), as: "name" }]} />}
              {(known.runs ?? []).length > 0 && (
                <section aria-label="Past runs">
                  <h3 className="ph">Past runs</h3>
                  <div className="card2">
                    {known.runs!.map((run, n) => {
                      const says = [ENDED[run.state] ?? "", clock(run.lasted_ms / 1000), run.cost_micros != null ? micros(run.cost_micros) : ""].filter(Boolean).join(", ");
                      const name = moment(new Date(run.started_at_ms).toISOString());
                      return desk.row(run.session)
                        ? <button key={n} type="button" className="at-fact fl-ran" title="Open its session" onClick={() => place.open(run.session)}><span>{name}</span><span>{says}</span></button>
                        : <div key={n} className="at-fact"><span>{name}</span><span>{says}</span></div>;
                    })}
                  </div>
                </section>
              )}
            </aside>
          </div>
        </>
      )}
    </Page>
  );
}

/** A text of a step, with the names that a run fills in. */
const Filled = ({ text }: { text: string }): ReactNode => text.split(/(\{\{[^}]*\}\})/u).map((it, n) => (it.startsWith("{{") ? <span key={n} className="fl-v">{spelled(it)}</span> : spelled(it)));

const Step = ({ it }: { it: Servo.PlannedStep }) => (
  <article style={{ marginLeft: it.depth * 26 }}>
    <h4>
      <span className="fl-k"><KindIcon of={it.kind} size={15} /></span>{spelled(it.name)}
      <span className="fl-set">{(it.notes ?? []).map((note, n) => <span key={n}>{spelled(sentence(note))}</span>)}</span>
    </h4>
    {it.text && (it.kind === "command" ? <code><Filled text={it.text} /></code> : <p style={{ whiteSpace: "pre-line" }}><Filled text={it.text} /></p>)}
  </article>
);

/** Asks what a workflow is given, and starts it in a session of its own. */
export function StartForm({ desk, place }: { desk: Desk; place: Place }) {
  const { starting } = useStore(desk.flows);
  return starting && <Form key={starting.it.name} it={starting.it} {...{ desk, place }} />;
}

/** The names of what is mostly more than a few words. */
const LONG = /^(task|goal|question|change|prompt|text|idea|description|what)$/iu;

function Form({ it, desk, place }: { it: Servo.OwnWorkflow; desk: Desk; place: Place }) {
  const inputs = it.inputs ?? [];
  const roots = desk.own.roots;
  const [root, setRoot] = useState(it.cwd ?? place.root ?? roots[0] ?? "");
  const [values, setValues] = useState<Record<string, string[]>>(() => Object.fromEntries(inputs.map((one) => [one.name, one.values ?? []])));
  const close = () => desk.flows.starts(null);
  const isLeft = (one: Servo.FormInput) => !one.optional && one.default == null && !(values[one.name] ?? []).some((text) => text.trim());
  const { flows } = desk;
  useEffect(() => void flows.read(), [flows]);
  // There, a run of this name is that of the project.
  const isTaken = !it.cwd && !!flows.all?.some((one) => one.name === it.name && one.cwd === root);
  const canStart = !!root && !inputs.some(isLeft) && !isTaken && (!!it.cwd || !!flows.all);
  const start = () => {
    if (!canStart) return;
    close();
    place.new(root);
    const at = place.conversation;
    if (at) desk.runs(at, it.name, argsOf(inputs, values));
  };
  const set = (name: string, all: string[]) => setValues((was) => ({ ...was, [name]: all }));
  const isBig = (one: Servo.FormInput) => one.takes === "several" || (one.takes === "text" && LONG.test(one.name));
  const [big, small] = [inputs.filter(isBig), inputs.filter((one) => !isBig(one))];
  const first = (big[0] ?? small[0])?.name;
  const hint = (one: Servo.FormInput) => one.default ?? (one.optional ? "Optional" : "Required");
  const limits = stopsAt(it.limits);
  return (
    <Dialog title={`Start ${flowTitle(it.name)}`} width={560} close={close}>
      <div className="fl-form">
        <p className="fl-lead">{[it.about && spelled(sentence(it.about)).replace(/[.]$/u, ""), limits && `It stops at ${limits}`].filter(Boolean).join(". ")}.</p>
        <div className="scroll sbody" style={{ gap: 16 }}>
          {big.map((one) => (
            <label key={one.name} className="fl-big">
              <span className="gl1">{spelled(capital(one.name))}</span>
              <textarea
                className="well garea" rows={one.takes === "several" ? 3 : 4} data-first={one.name === first || undefined}
                placeholder={one.takes === "several" ? `${one.about ? `${sentence(one.about)}. ` : ""}One on each line` : sentence(one.about || hint(one))} value={(values[one.name] ?? []).join("\n")}
                onChange={(event) => set(one.name, one.takes === "several" ? event.target.value.split("\n") : [event.target.value])}
                onKeyDown={(event) => event.key === "Enter" && event.metaKey && start()}
              />
            </label>
          ))}
          <div className="card2">
            {small.map((one) => (
              <label key={one.name} className="gfl">
                <span style={{ flex: 1, minWidth: 0 }}><span className="gl1">{spelled(capital(one.name))}</span>{one.about && <span className="gl2">{spelled(sentence(one.about))}</span>}</span>
                {one.takes === "choice" ? (
                  <select className="well gin" style={{ width: 230 }} value={values[one.name]?.[0] ?? ""} onChange={(event) => set(one.name, [event.target.value])}>
                    <option value="">{one.default ?? (one.optional ? "Leave it out" : "Choose")}</option>
                    {one.choices.map((text) => <option key={text} value={text}>{text}</option>)}
                  </select>
                ) : (
                  <input
                    type="text" className="well gin" style={{ width: 230 }} spellCheck={false} data-first={one.name === first || undefined} inputMode={one.takes === "number" ? "decimal" : "text"}
                    placeholder={one.takes === "file" && isLeft(one) ? "Path of a file" : hint(one)} value={values[one.name]?.[0] ?? ""} onChange={(event) => set(one.name, [event.target.value])}
                    onKeyDown={(event) => event.key === "Enter" && !event.nativeEvent.isComposing && start()}
                  />
                )}
              </label>
            ))}
            <label className="gfl">
              <span style={{ flex: 1, minWidth: 0 }}><span className="gl1">Project</span><span className="gl2">Its session starts there</span></span>
              {it.cwd ? <span>{spelled(desk.nameOf(it.cwd))}</span> : (
                <select className="well gin" style={{ width: 230 }} value={root} onChange={(event) => setRoot(event.target.value)}>
                  {roots.map((one) => <option key={one} value={one}>{desk.nameOf(one)}</option>)}
                </select>
              )}
            </label>
          </div>
          {isTaken && <Wrong of={`${spelled(desk.nameOf(root))} has its own ${flowTitle(it.name)}, which would start instead. Start that one, or choose another project`} />}
        </div>
        <div className="fl-ff">
          <button type="button" className="ch lt" onClick={close}>Cancel</button>
          <button type="button" className="ch go" disabled={!canStart} data-first={!first || undefined} onClick={once(start)}>Start</button>
        </div>
      </div>
    </Dialog>
  );
}
