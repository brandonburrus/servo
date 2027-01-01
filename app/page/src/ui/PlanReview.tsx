import type * as Servo from "servo-protocol";
import { type KeyboardEvent, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import { Shown } from "../model/files";
import { type Review, isWhole, wordsOf } from "../model/review";
import { spelled } from "../model/seen";
import type { SheetOf } from "../model/slash";
import { useStore } from "../model/store";
import { sentence, sized } from "../model/words";
import { Review as Reading } from "../model/review";
import { Ui } from "./icons";
import { once } from "./OwnPages";
import { Code, Inward, Pictures, Rich } from "./Rich";
import { Segments } from "./Segments";
import { Tasks } from "./Tasks";

/** A review that opens by itself takes no answer from a click that was meant for what it covers, for so long. */
const TOO_SOON = 500;

/** The plan that waits for an answer, on the whole of the conversation. */
export function PlanReview({ at, it, isLight }: { at: Conversation; it: Review; isLight: boolean }) {
  const [began] = useState(() => performance.now());
  return <Reviewed at={at} it={it} isLight={isLight} leave={() => at.settlesPlan(null)} answer={(one) => performance.now() - began > TOO_SOON && at.settlesPlan(one)} />;
}

/** The plan that is worked on, which takes notes for Servo. */
export function PlanPage({ at, page, isLight }: { at: Conversation; page: SheetOf<"page">; isLight: boolean }) {
  const { review } = page.content as Servo.ShownContentReview;
  const [it] = useState(() => new Reading(page.title, review, null));
  useLayoutEffect(() => it.shows(page.title, review), [it, page.title, review]);
  useEffect(() => {
    if (page.said) it.fails(page.said);
  }, [it, page.said]);
  const leave = () => {
    at.slash.act(page, "keep", [], it.notes);
    at.slash.close(page);
  };
  return <Reviewed at={at} it={it} isLight={isLight} leave={leave} send={() => it.isNoted && at.slash.act(page, "send", [], it.takes())} />;
}

function Reviewed({ at, it, isLight, leave, answer, send }: {
  at: Conversation; it: Review; isLight: boolean; leave: () => void;
  answer?: (it: Servo.ReviewChoice) => void; send?: () => void;
}) {
  useStore(it);
  const own = useRef<HTMLElement>(null);
  const scrolled = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  const { tabs, content, isNoted, wants } = it;
  const tab = tabs[it.tab];
  const pictures = useMemo(() => new Shown("", (path) => at.readsBeside(it.tabs, path)), [at, it]);
  useEffect(() => () => pictures.forget(), [pictures]);
  useEffect(() => own.current?.focus({ preventScroll: true }), []);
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
      else leave();
    } else if (event.key === "n" && event.target === own.current && !event.metaKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      field.current?.focus();
    }
  };
  const lead = (link: string) => {
    const to = it.named(link);
    return to < 0 ? null : () => it.turns(to);
  };
  return (
    <section ref={own} className="in plan-page" tabIndex={-1} aria-label={spelled(it.title)} onKeyDown={keys}>
      <div className="plan-top">
        <button type="button" className="tx t13" title="Back to the conversation  esc" onClick={once(leave)}>‹ Conversation</button>
        {tabs.length > 1 && (
          <Segments label="Parts of the plan">
            {tabs.map((one, n) => (
              <button key={one.name} type="button" className={`sg ${n === it.tab ? "on" : ""}`} aria-pressed={n === it.tab} onClick={() => it.turns(n)}>
                {spelled(one.name)}{one.note && <span className="vn">{spelled(one.note)}{one.warns && <b>{spelled(one.warns)}</b>}</span>}
              </button>
            ))}
          </Segments>
        )}
      </div>
      <div ref={scrolled} className="scroll plan-body" onScroll={(event) => tab && it.spots.set(tab.name, event.currentTarget.scrollTop)}>
        <Pictures.Provider value={{ isLight, of: (link) => pictures.of(link) }}>
          <Inward.Provider value={lead}>
            <div className="plan-text">{tab?.parts.map((one, n) => <Part key={`${it.tab} ${n}`} it={one} pictures={pictures} />)}</div>
          </Inward.Provider>
        </Pictures.Provider>
      </div>
      <div className="plan-foot">
        {it.problem && <p className="serr" role="alert">{spelled(sentence(it.problem))}</p>}
        {!isWhole(content) && <p className="plan-old"><Ui of="triangle-alert" size={15} color="var(--need)" />This app is too old to show all of it. Answer it in a terminal</p>}
        <textarea
          ref={field} className="well" rows={1} aria-label="Notes" value={it.notes}
          placeholder={wants ? spelled(content.wanted ?? "") : answer ? "Write notes while you read" : spelled(content.hint ?? "")} onChange={(event) => it.write(event.target.value)}
          onKeyDown={(event) => {
            if (!send || event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
            event.preventDefault();
            send();
          }}
        />
        {answer ? <Answers it={it} answer={answer} /> : <div className="plan-acts"><span /><button type="button" className="ch go" disabled={!isNoted} onClick={send}>Send</button></div>}
      </div>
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
