import type * as Servo from "servo-protocol";
import { useEffect, useRef, useState } from "react";
import type { Waiting } from "../model/attention";
import type { Conversation } from "../model/conversation";
import type { Place } from "../model/place";
import { isPending } from "../model/pulls";
import { useStore } from "../model/store";
import { Icon, Ui } from "./icons";

/** How long news stands there before it goes by itself, and how long that takes. attention.css has the second too. */
const STANDS = 8_000;
const FADES = 600;

/** What waits for the owner and is not in this conversation: one thing at a time, and the others behind a button. */
export function AttentionLine({ at, place, hasSide, offers, isHidden, isUnder }: {
  at: Conversation; place: Place; hasSide: boolean; offers: Servo.ModelOffers | null;
  /** Servo asks something, or the conversation is not in view. */
  isHidden: boolean;
  /** It stands under the field of a new session. */
  isUnder: boolean;
}) {
  const { desk } = place;
  const attention = useStore(desk.attention);
  useStore(at.slash);
  const { isFront } = useStore(desk.notices);
  const [isOpen, setOpen] = useState(false);
  const [isOver, setOver] = useState(false);
  const { root, isWorking, pull } = at;
  const isRunning = at.slash.running !== null;
  const isReady = desk.server.state.is === "ready";
  // A turn, a command or another window may have changed what waits.
  useEffect(() => {
    if (isReady && isFront) attention.read(root);
  }, [attention, root, isReady, isFront, isWorking, isRunning, desk.changes]);
  const number = pull && isPending(pull.state) ? pull.number : null;
  useEffect(() => (isReady && number !== null ? at.repository.watch(number) : undefined), [at.repository, number, isReady]);

  const nameOf = (model: string) =>
    offers?.providers.flatMap((it) => it.models.map((one) => ({ one, name: `${it.name}/${one.id}` }))).find((it) => it.name === model)?.one.display_name
      ?? model.split("/").slice(1).join("/") ?? model;
  const all = isHidden ? [] : attention.of(at, place, hasSide, nameOf);
  const [first, ...others] = all;
  const shows = isOpen && others.length > 0;
  useEffect(() => {
    if (!others.length) setOpen(false);
  }, [others.length]);
  // What goes from under the pointer never hears that it left.
  useEffect(() => setOver(false), [all.length]);
  const isGoing = useNews(first, isOver || shows || !isFront);
  if (!first) return null;

  const act = (it: Waiting) => {
    setOpen(false);
    it.does();
  };
  const line = (
    <>
      {/* Beside the line, since WebKit tells nobody that the pointer left something that is gone. */}
      {shows && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => setOpen(false)} />}
      <div className="atl-w" onPointerEnter={() => setOver(true)} onPointerLeave={() => setOver(false)}>
        <div key={first.key} className={`glass atl-l in ${isGoing ? "gone" : ""}`} role="status">
          <Mark of={first} />
          <span className="cut" title={first.text}>{first.text}</span>
          <button type="button" className="atl-a" onClick={() => act(first)}>{first.act}</button>
          {others.length > 0 ? (
            <button type="button" className="atl-m" aria-expanded={shows} onClick={() => setOpen(!shows)}>
              {others.length} more<Icon of="DOWN" />
            </button>
          ) : <PutAway it={first} />}
        </div>
        <div className={`glass pop atl-p ${shows ? "on" : ""}`} role="group" aria-label="What waits for you" inert={!shows}>
          {others.map((it) => (
            <div key={it.key} className="atl-r">
              <Mark of={it} />
              <span>{it.text}</span>
              <button type="button" className="ch sml" onClick={() => act(it)}>{it.act}</button>
              <PutAway it={it} />
            </div>
          ))}
        </div>
      </div>
    </>
  );
  return isUnder ? <div className="atl-f">{line}</div> : line;
}

const Mark = ({ of }: { of: Waiting }) => <Ui of={of.icon} size={15} color={of.isUrgent ? "var(--need)" : "var(--dim)"} />;
const PutAway = ({ it }: { it: Waiting }) => (
  <button type="button" className="ib xs atl-x" aria-label="Put it away" title="Put it away" onClick={it.drop}><Icon of="X" /></button>
);

/** Lets news go after a while. Only the time counts in which the owner could have read it. */
function useNews(it: Waiting | undefined, isHeld: boolean): boolean {
  const left = useRef(STANDS);
  const [isGoing, setGoing] = useState(false);
  const key = it?.isNews ? it.key : null;
  const drop = useRef(it?.drop);
  drop.current = it?.drop;
  useEffect(() => {
    left.current = STANDS;
  }, [key]);
  useEffect(() => {
    if (key === null || isHeld) return;
    const since = Date.now();
    const fades = setTimeout(() => setGoing(true), left.current);
    const goes = setTimeout(() => drop.current?.(), left.current + FADES);
    return () => {
      clearTimeout(fades);
      clearTimeout(goes);
      setGoing(false);
      // Who looks at it while it goes has it back for a moment.
      left.current = Math.max(1_000, left.current - (Date.now() - since));
    };
  }, [key, isHeld]);
  return isGoing;
}
