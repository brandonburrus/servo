import type * as Servo from "servo-protocol";
import { useEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Host } from "../model/host";
import { type Look, type McpViews, type Seat, keyOf, titleOf } from "../model/mcp-views";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { LinkDialog } from "./Canvas";
import { Bar, Coming } from "./Coming";
import { Icon, Line, ServerLogo, Ui, WIDE } from "./icons";
import { useLight } from "./light";
import { lookAround } from "./mcp-look";
import { Grow } from "./Parts";

/** So long a frame stays after it is out of sight, in milliseconds, since a view may still save something. */
const LEAVES = 400;

const Name = ({ of }: { of: Servo.McpViewFacts }) => (
  <><span className="mvl"><ServerLogo of={null} size={14} /></span><b className="cut">{titleOf(of)}</b><span className="cut mvs">mcp-{spelled(of.server)}</span></>
);
const Wide = ({ press }: { press: () => void }) => (
  <button type="button" className="ib" aria-label="Show in the whole window" title="Show in the whole window" onClick={press}><Line d={WIDE} size={15} /></button>
);

/** One view in its frame, or why it is not there. Its frame stays the same one when it gets the whole window. */
function View({ seat, host, name, isWhole, isShown = true }: { seat: Seat; host: Host; name: string; isWhole: boolean; isShown?: boolean }) {
  useStore(seat);
  const own = useRef<HTMLDivElement>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  const theme = useLight() ? "light" : "dark";
  const look = (): Look => lookAround(own.current!, theme);
  const mode = isWhole ? "fullscreen" : "inline";
  const isThere = seat.stage === "there";
  useEffect(() => seat.looks(look(), mode), [seat, theme, mode, isThere]);
  useEffect(() => {
    if (!frame.current) return;
    const eye = new ResizeObserver(() => seat.looks(null, mode));
    eye.observe(frame.current);
    return () => eye.disconnect();
  }, [seat, mode, seat.page]);
  if (seat.stage === "failed")
    return (
      <div ref={own} className="mvb" hidden={!isShown}>
        <span>This view did not load</span><button type="button" className="ch lt" onClick={() => seat.again()}>Try again</button>
      </div>
    );
  return (
    <div ref={own} className="mvp" style={isWhole ? undefined : { height: seat.height }} hidden={!isShown}>
      {seat.page && host.view && (
        <iframe
          key={seat.round} ref={frame} title={name} src={host.view(seat.sites)} sandbox="allow-scripts" allow="" referrerPolicy="no-referrer"
          tabIndex={isShown && isThere ? 0 : -1} style={{ colorScheme: theme, visibility: isShown && isThere ? undefined : "hidden" }}
          onLoad={(event) => seat.takes(event.currentTarget, look())}
        />
      )}
      {!isThere && <Coming label={`Opening ${name}`} className="mvc"><Bar w="34%" h={18} /><Bar w="86%" /><Bar w="72%" /></Coming>}
    </div>
  );
}

/** A seat for `facts` as long as `isOn`, and a moment longer for its view to end. */
function useSeat(views: McpViews, facts: Servo.McpViewFacts, isOn: boolean): Seat | null {
  const [seat, setSeat] = useState<Seat | null>(null);
  useEffect(() => {
    if (!isOn) return;
    const it = views.seat(facts);
    setSeat(it);
    void it.begins();
    return () => {
      it.ends();
      setTimeout(() => setSeat((now) => (now === it ? null : now)), LEAVES);
    };
  }, [views, facts.id, isOn]);
  return seat;
}

/** The strip over a view in the whole window. */
const Back = ({ views, facts }: { views: McpViews; facts: Servo.McpViewFacts }) => (
  <header className="mvt" data-tauri-drag-region>
    <button type="button" className="ch lt" data-whole title="Back to the conversation  esc" onClick={() => views.fills(null)}><Ui of="arrow-left" size={15} />Back to the conversation</button>
    <Name of={facts} />
  </header>
);

/** Where the conversation shows one. */
export function McpViewCard({ at, block }: { at: Conversation; block: Servo.BlockCommon & Servo.NoteBlock }) {
  const facts = block.mcp_view!;
  const views = useStore(at.mcpViews);
  // Called again, the newer one is what is shown, and this folds to a line.
  const isNewest = useNewest(at, facts);
  const host = views.around.host();
  const isPinned = views.isPinned(facts);
  const canOpen = !at.inside && !!host.view && !isPinned && (isNewest || views.isOpened(facts.id));
  // One that is there stays when the session closes. Otherwise the owner opens it, and the session with it.
  const was = useRef(false);
  const isOpen = canOpen && (views.isLive || was.current || views.isOpened(facts.id));
  was.current = isOpen;
  const seat = useSeat(views, facts, isOpen);
  const canFill = useCanFill(seat);
  const isWhole = isOpen && views.whole === facts.id;
  const name = titleOf(facts);
  return (
    <div className={isOpen ? `mv ${isWhole ? "whole" : ""}` : "mvx"} data-b={block.order} style={isWhole ? { height: 40 + (seat?.height ?? 0) } : undefined}>
      {!isOpen ? (
        at.inside || !host.view ? <span className="mvf"><Name of={facts} /></span>
        : (
          <button type="button" className="mvf" aria-expanded={isPinned ? undefined : false} title={isPinned ? "It is pinned above the message field" : isNewest ? "Open this view" : "Open this older view"} onClick={() => views.presses(facts)}>
            {isPinned ? <Ui of="pin" size={14} color="var(--dim)" /> : <Icon of="CHEV" />}<Name of={facts} />
          </button>
        )
      ) : isWhole ? null : (
        <header>
          <Name of={facts} /><span style={{ flex: 1 }} />
          {!isNewest && <button type="button" className="ib" aria-label="Fold" title="Fold" onClick={() => { was.current = false; views.folds(facts); }}><Ui of="chevron-up" size={15} /></button>}
          {isNewest && <button type="button" className="ib" aria-label="Pin above the message field" title="Pin above the message field" onClick={() => views.pins(facts, true)}><Ui of="pin" size={15} /></button>}
          {canFill && <Wide press={() => views.fills(facts.id)} />}
        </header>
      )}
      {seat ? (
        <div className={isWhole ? "mvw" : isOpen ? "" : "mvgone"} inert={!isOpen}>
          {isWhole && <Back views={views} facts={facts} />}
          <View seat={seat} host={host} name={name} isWhole={isWhole} />
        </div>
      ) : isOpen && <div className="mvp" style={{ height: views.heightOf(facts) }} />}
    </div>
  );
}

const useCanFill = (seat: Seat | null) => {
  const [can, setCan] = useState(false);
  useEffect(() => {
    const see = () => setCan(!!seat && seat.canFill && seat.stage === "there");
    see();
    return seat?.subscribe(see);
  }, [seat]);
  return can;
};

/** Whether no newer one of the same view is in the conversation. */
function useNewest(at: Conversation, facts: Servo.McpViewFacts): boolean {
  const key = keyOf(facts);
  const look = () => {
    const last = at.transcript.loaded.findLast(({ block }) => block.kind === "note" && !!block.mcp_view && keyOf(block.mcp_view) === key)?.block;
    return !last || (last.kind === "note" && last.mcp_view!.id === facts.id);
  };
  const [is, setIs] = useState(look);
  useEffect(() => {
    const see = () => setIs(look());
    see();
    return at.transcript.subscribe(see);
  }, [at, key, facts.id]);
  return is;
}

/** The pinned views, above the message field. They fold by themselves while Servo asks something. */
export function McpDock({ at, isAsking }: { at: Conversation; isAsking: boolean }) {
  const views = useStore(at.mcpViews);
  const host = views.around.host();
  const { pinned, front } = views;
  const isOpen = views.isUp && !isAsking;
  const [canFill, setCanFill] = useState<string | null>(null);
  if (!front || !host.view) return null;
  const wholeOne = pinned.find((it) => it.id === views.whole);
  return (
    <section className={`glass mvd ${wholeOne ? "whole" : ""}`} aria-label="Pinned views">
      <header>
        {pinned.length > 1 ? (
          <div className="mvdt" role="tablist">
            {pinned.map((it) => (
              <button key={keyOf(it)} type="button" role="tab" aria-selected={it === front} title={`mcp-${spelled(it.server)}`} className={it === front && isOpen ? "on" : ""} onClick={() => views.goes(it)}>
                <span className="mvl"><ServerLogo of={null} size={14} /></span><span className="cut">{titleOf(it)}</span>
              </button>
            ))}
          </div>
        ) : <><Name of={front} /><span style={{ flex: 1 }} /></>}
        <button type="button" className="ib mvu" aria-label="Unpin" title="Put it back into the conversation" onClick={() => views.pins(front, false)}><Ui of="pin" size={15} /></button>
        {canFill === front.id && isOpen && <Wide press={() => views.fills(front.id)} />}
        {!isAsking && (
          <button type="button" className="ib" aria-label={isOpen ? "Minimize" : "Show"} title={isOpen ? "Minimize" : "Show"} aria-expanded={isOpen} onClick={() => views.minimizes(isOpen)}>
            <Ui of={isOpen ? "chevron-down" : "chevron-up"} size={16} />
          </button>
        )}
      </header>
      <Grow show={isOpen || !!wholeOne}>
        {pinned.map((it) => <Docked key={keyOf(it)} {...{ views, host }} facts={it} isFront={it === front} fills={(can) => it === front && setCanFill(can ? it.id : null)} />)}
      </Grow>
    </section>
  );
}

/** One pinned view. When its tool is called again, the old page stays until the new one is there. */
function Docked({ views, host, facts, isFront, fills }: { views: McpViews; host: Host; facts: Servo.McpViewFacts; isFront: boolean; fills: (can: boolean) => void }) {
  const [shown, setShown] = useState(facts);
  const all = shown.id === facts.id ? [facts] : [shown, facts];
  return all.map((it) => (
    <DockedPage key={it.id} {...{ views, host, fills }} facts={it} isFront={isFront} isShown={it.id === shown.id} isThere={() => it === facts && setShown(facts)} />
  ));
}
function DockedPage({ views, host, facts, isFront, isShown, isThere, fills }: {
  views: McpViews; host: Host; facts: Servo.McpViewFacts; isFront: boolean; isShown: boolean; isThere: () => void; fills: (can: boolean) => void;
}) {
  const seat = useSeat(views, facts, true);
  const canFill = useCanFill(seat);
  const isWhole = isShown && views.whole === facts.id;
  useEffect(() => {
    if (isFront && isShown) fills(canFill);
  }, [isFront, isShown, canFill]);
  useEffect(() => {
    const see = () => void ((seat?.stage === "there" || seat?.stage === "failed") && isThere());
    see();
    return seat?.subscribe(see);
  }, [seat, facts.id]);
  const isSeen = isFront && isShown;
  return (
    <div className={isWhole ? "mvw" : isSeen ? "mvds scroll" : "mvds mvgone"} inert={!isSeen}>
      {isWhole && <Back views={views} facts={facts} />}
      {seat ? <View seat={seat} host={host} name={titleOf(facts)} isWhole={isWhole} isShown /> : <div className="mvp" style={{ height: views.heightOf(facts) }} />}
    </div>
  );
}

/** What a view wants to load from elsewhere. Nothing of it is loaded until the owner says so. */
export function SitesCard({ views, write }: { views: McpViews; write: () => void }) {
  const { asks } = useStore(views);
  if (!asks) return null;
  const { title, why, sites } = asks;
  return (
    <section className="glass ask mva" aria-label="A view asks" tabIndex={-1}>
      <div className="qtop"><h2>{title}</h2><span><button type="button" className="tx" title="Write a message first, and answer after it" onClick={write}>Write a message</button></span></div>
      <p>{why}</p>
      <div className="paper cva">{sites.map((it) => <div key={it}>{it}</div>)}</div>
      <div className="askb">
        <button type="button" className="ch lt" onClick={() => views.answers(false)}>Don’t allow</button>
        <span style={{ flex: 1 }} />
        <button type="button" className="ch go" onClick={() => views.answers(true)}>Allow</button>
      </div>
    </section>
  );
}

export function McpLink({ at }: { at: Conversation }) {
  const views = useStore(at.mcpViews);
  const { link } = views;
  if (link === null) return null;
  return <LinkDialog who="A view" address={link} close={() => views.answered(false)} open={() => { views.answered(true); views.around.host().openLink(link); }} />;
}
