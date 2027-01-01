import type * as Servo from "servo-protocol";
import { type KeyboardEvent, type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import { Shown } from "../model/files";
import { type Review, isWhole, wordsOf } from "../model/review";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { sentence, sized } from "../model/words";
import { Ui } from "./icons";
import { useLight } from "./light";
import { once } from "./OwnPages";
import { Code, Inward, Pictures, Rich } from "./Rich";
import { Segments } from "./Segments";
import { Tasks } from "./Tasks";

/** A review that opens by itself takes no answer from a click that was meant for what it covers, for so long. */
const TOO_SOON = 500;

/** The plan in the side panel: one that waits for an answer, or one that is worked on, to read. */
export function PlanTab({ at, isOpen, leave }: { at: Conversation; isOpen: boolean; leave?: () => void }) {
  useStore(at);
  const { running } = useStore(at.slash);
  const { review, planRead, plan, planOver } = at;
  const facts = plan ?? planOver;
  useEffect(() => {
    if (isOpen) at.readsPlan();
  }, [at, isOpen, plan?.id, plan?.state, plan?.title, !running]);
  const it = review ?? planRead;
  if (it) return <Reviewed key={it.question ?? "read"} at={at} it={it} facts={review ? null : facts} leave={leave} />;
  const { state, title = "", tasks = [] } = facts ?? {};
  return (
    <section className="plan-page" aria-label="Plan">
      <Top leave={leave} />
      <div className="scroll plan-body">
        <div className="plan-text">
          {state === "planning" ? <p className="plan-label">Servo is writing the plan</p> : <><Rich text={`# ${title}`} /><Tasks of={tasks} /></>}
        </div>
      </div>
      {state === "waiting" && <div className="plan-foot"><div className="plan-acts"><span /><button type="button" className="ch go" onClick={() => at.opensPlan()}>Review</button></div></div>}
    </section>
  );
}

/** The plan over the conversation, in a window without room for the side panel. It goes once it is answered. */
export function PlanOver({ at }: { at: Conversation }) {
  const isAsked = !!at.review && !at.review.isOver;
  const wasAsked = useRef(isAsked);
  useEffect(() => {
    if (wasAsked.current && !isAsked) at.closesPlan();
    wasAsked.current = isAsked;
  }, [at, isAsked]);
  return <div className="in plan-over"><PlanTab at={at} isOpen leave={() => at.closesPlan()} /></div>;
}

const Top = ({ leave, children }: { leave: (() => void) | undefined; children?: ReactNode }) =>
  leave || children ? <div className="plan-top">{leave && <button type="button" className="tx t13" title="Back to the conversation" onClick={once(leave)}>‹ Conversation</button>}{children}</div> : null;

/** `tab` with its tasks as they stand now. */
function current(tab: Servo.ReviewTab, { tasks = [], done = 0, total = 0, failed = 0 }: Servo.PlanFacts): Servo.ReviewTab {
  if (!tab.parts.some((one) => one.type === "tasks")) return tab;
  const count = { note: `${done} of ${total}${failed ? "," : ""}`, warns: failed ? `${failed} failed` : "" };
  const parts = tab.parts.map((one, n) =>
    one.type === "tasks" ? { ...one, tasks }
    // The line over them has the count too.
    : one.type === "label" && one.note && tab.parts[n + 1]?.type === "tasks" ? { ...one, ...count } : one);
  return { ...tab, ...(tab.note ? count : {}), parts };
}

/** `facts` is how a plan stands that is only read. */
function Reviewed({ at, it, facts, leave }: { at: Conversation; it: Review; facts: Servo.PlanFacts | null; leave: (() => void) | undefined }) {
  useStore(it);
  const own = useRef<HTMLElement>(null);
  const scrolled = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  const { tabs, content, wants } = it;
  const shown = tabs[it.tab];
  const tab = shown && facts ? current(shown, facts) : shown;
  const [began] = useState(() => performance.now());
  const isAsked = it.question !== null;
  const answer = (one: Servo.ReviewChoice) => void (performance.now() - began > TOO_SOON && at.settlesPlan(one));
  const isLight = useLight();
  const pictures = useMemo(() => new Shown("", (path) => at.readsBeside(it.tabs, path)), [at, it]);
  useEffect(() => () => pictures.forget(), [pictures]);
  useEffect(() => {
    if (wants) field.current?.focus();
  }, [wants]);
  useLayoutEffect(() => {
    scrolled.current!.scrollTop = it.spots.get(tab?.name ?? "") ?? 0;
  }, [it, it.tab]);
  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      // It goes back only when nothing smaller is left to close.
      if (event.target === field.current) own.current!.focus({ preventScroll: true });
      else if (leave) leave();
      else at.toField?.();
    } else if (isAsked && event.key === "n" && event.target === own.current && !event.metaKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      field.current?.focus();
    }
  };
  const lead = (link: string) => {
    const to = it.named(link);
    return to < 0 ? null : () => it.turns(to);
  };
  return (
    <section ref={own} className="plan-page" tabIndex={-1} aria-label={spelled(it.title)} onKeyDown={keys}>
      <Top leave={leave}>
        {tabs.length > 1 && (
          <Segments label="Parts of the plan">
            {(facts ? tabs.map((one) => current(one, facts)) : tabs).map((one, n) => (
              <button key={one.name} type="button" className={`sg ${n === it.tab ? "on" : ""}`} aria-pressed={n === it.tab} onClick={() => it.turns(n)}>
                {spelled(one.name)}{one.note && <span className="vn">{spelled(one.note)}{one.warns && <b>{spelled(one.warns)}</b>}</span>}
              </button>
            ))}
          </Segments>
        )}
      </Top>
      <div ref={scrolled} className="scroll plan-body" onScroll={(event) => tab && it.spots.set(tab.name, event.currentTarget.scrollTop)}>
        <Pictures.Provider value={{ isLight, of: (link) => pictures.of(link) }}>
          <Inward.Provider value={lead}>
            <div className="plan-text">{tab?.parts.map((one, n) => <Part key={`${it.tab} ${n}`} it={one} pictures={pictures} />)}</div>
          </Inward.Provider>
        </Pictures.Provider>
      </div>
      {(isAsked || it.problem || !isWhole(content)) && (
        <div className="plan-foot">
          {it.problem && <p className="serr" role="alert">{spelled(sentence(it.problem))}</p>}
          {!isWhole(content) && <p className="plan-old"><Ui of="triangle-alert" size={15} color="var(--need)" />This app is too old to show all of it{isAsked && ". Answer it in a terminal"}</p>}
          {isAsked && (
            <>
              <textarea
                ref={field} className="well" rows={1} aria-label="Notes" value={it.notes}
                placeholder={wants ? spelled(content.wanted ?? "") : "Write notes while you read"} onChange={(event) => it.write(event.target.value)}
              />
              <Answers it={it} answer={answer} />
            </>
          )}
        </div>
      )}
    </section>
  );
}

/** The answers. What approves is on the right, with the other ways to do that in a menu. */
function Answers({ it, answer }: { it: Review; answer: (it: Servo.ReviewChoice) => void }) {
  const [isOpen, setOpen] = useState(false);
  const { answers, isNoted, isBusy } = it;
  const [first] = answers;
  const main = first && !first.needs_notes && !first.more && answers.length > 1 && isWhole(it.content) ? first : null;
  const ways = answers.filter((one) => one !== main && (one.more || one.then));
  const plain = answers.filter((one) => one !== main && !ways.includes(one));
  const last = plain.filter((one) => !one.needs_notes);
  const back = plain.filter((one) => one.needs_notes);
  const say = (one: Servo.ReviewChoice) => wordsOf(one, isNoted, it.givenFor(one.id));
  return (
    <div className="plan-acts">
      {last.map((one) => <button key={one.id} type="button" className="tx t13" title={say(one).says} disabled={isBusy} onClick={() => answer(one)}>{say(one).label}</button>)}
      <span />
      {back.map((one) => <button key={one.id} type="button" className="ch" title={say(one).says} disabled={isBusy} onClick={() => answer(one)}>{say(one).label}</button>)}
      {main && <button type="button" className="ch go" title={say(main).says} disabled={isBusy} onClick={() => answer(main)}>{say(main).label}</button>}
      {ways.length > 0 && (
        <div className="plan-more" onKeyDown={(event) => {
          if (event.key !== "Escape" || !isOpen) return;
          event.stopPropagation();
          setOpen(false);
        }}>
          {isOpen && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => setOpen(false)} />}
          <button type="button" className={`ch plan-arrow ${isOpen ? "on" : ""}`} aria-label="Other ways to approve" title="Other ways to approve" aria-expanded={isOpen} disabled={isBusy} onClick={() => setOpen(!isOpen)}><Ui of="chevron-down" size={14} /></button>
          <div className={`glass pop plan-ways ${isOpen ? "on" : ""}`} role="group" aria-label="Other ways to approve" inert={!isOpen}>
            {ways.map((one) => <Way key={one.id} it={it} one={one} says={say(one)} answer={() => answer(one)} />)}
          </div>
        </div>
      )}
    </div>
  );
}

function Way({ it, one, says, answer }: { it: Review; one: Servo.ReviewChoice; says: Servo.ReviewWords; answer: () => void }) {
  const given = it.givenFor(one.id);
  return (
    <div className="plan-way">
      <b>{says.label}</b>
      <p>{says.says}</p>
      {one.more?.fields.map((field) => (
        <label key={field.id}>
          <span>{spelled(field.label)}</span>
          {field.choices?.length ? (
            <select className="well" value={given[field.id] ?? field.value} onChange={(event) => it.gives(one.id, field.id, event.target.value)}>
              {field.choices.map((name) => <option key={name} value={name}>{spelled(name)}</option>)}
            </select>
          ) : (
            <input type="text" className="well" spellCheck={false} placeholder={spelled(field.hint ?? "")} value={given[field.id] ?? field.value} onChange={(event) => it.gives(one.id, field.id, event.target.value)} />
          )}
        </label>
      ))}
      <button type="button" className="ch" disabled={it.isBusy} onClick={answer}>{says.label}</button>
    </div>
  );
}

function Part({ it, pictures }: { it: Servo.ReviewPart; pictures: Shown }) {
  switch (it.type) {
    case "markdown": return it.change ? <div className={`plan-change ${it.change === "new" ? "is-new" : "gone"}`}><Rich text={it.text} /></div> : <Rich text={it.text} />;
    case "said": return <div className="plan-said"><b>{spelled(it.title)}</b><p>{spelled(it.text)}</p></div>;
    case "label": return <p className="plan-label">{spelled(it.text)}{it.note && <span>{spelled(it.note)}</span>}{it.warns && <span className="bad">{spelled(it.warns)}</span>}</p>;
    case "tasks": return <Tasks of={it.tasks} />;
    case "code": return <Code code={it.text} name={it.language ?? null} />;
    case "picture": return <Drawn it={it} pictures={pictures} />;
    case "rule": return <hr />;
    default: return null;
  }
}

function Drawn({ it, pictures }: { it: Servo.ReviewPartPicture; pictures: Shown }) {
  const [url, setUrl] = useState<string | null>(null);
  const isKnown = it.width > 0 && it.height > 0;
  useEffect(() => {
    let isOver = false;
    void pictures.of(encodeURIComponent(it.name)).then((found) => !isOver && setUrl(found));
    return () => {
      isOver = true;
    };
  }, [pictures, it.name]);
  return (
    <figure className="plan-picture">
      {/* Its room is there before it is, so nothing jumps. */}
      <div style={isKnown ? { aspectRatio: `${it.width} / ${it.height}`, maxWidth: it.width } : {}}>{url && <img src={url} alt={spelled(it.name)} />}</div>
      <figcaption>{[spelled(it.name), ...(isKnown ? [`${it.width} × ${it.height}`] : []), sized(it.bytes)].join("  ")}</figcaption>
    </figure>
  );
}
