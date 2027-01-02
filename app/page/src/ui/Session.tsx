import { Bar, Coming } from "./Coming";
import { McpDock, McpLink, SitesCard } from "./McpView";
import { isInList, isNaming } from "./NameField";
import type * as Servo from "servo-protocol";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { commandOffers, commandsSource, skillsSource, drawingOf, valuesSource } from "../model/commands";
import { type CardKey, type Conversation, otherWay } from "../model/conversation";
import { isKeyOf, withHint } from "../model/keys";
import type { How } from "../model/names";
import type { Desk } from "../model/desk";
import { type Mention, type Said, saidIn } from "../model/mention";
import { filesSource, numbersSource } from "../model/mentions";
import { Finder } from "../model/offers";
import type { Notices } from "../model/notices";
import type { Place } from "../model/place";
import { leadOf, skillsSaid } from "../model/began";
import { firstNewer } from "../model/rows";
import { spelled } from "../model/seen";
import { Problem } from "../model/server";
import type { Request } from "../model/fixes";
import { useStore } from "../model/store";
import { isShell } from "../model/typed";
import * as Words from "../model/words";
import { twins } from "../design/orbit.js";
import { AgentsButton } from "./Agents";
import { AttentionLine } from "./Attention";
import { AskCard, FoldedCard, LaterCard, NeedCard, leaves, needTitle } from "./Cards";
import { FlowButton } from "./FlowRun";
import { FromAutomation } from "./FromAutomation";
import { AttachedRow } from "./Attached";
import { DictationDialog, Microphone, useDictation } from "./Dictate";
import { HandoffCard } from "./Began";
import { PlanButton } from "./PlanCard";
import { PlanOver } from "./PlanReview";
import { LinkCard } from "./LinkCard";
import { PullsNear } from "./PullLinks";
import { showsMention } from "./MentionCards";
import { Refs, sentRefs } from "../model/refs";
import { sessionsSource } from "../model/session-names";
import { FixCard, FixWaits } from "./FixCard";
import { Field, type FieldHandle, type KeptField } from "./Field";
import { iconUrlOf } from "./FileIcon";
import { SiteIcon, short as shortAddress } from "./Web";
import { SaidText, Tip } from "./Mention";
import { FindInTalk } from "./FindInTalk";
import { Icon, Line, Ui, WIDE } from "./icons";
import { PromptPage } from "./PromptPage";
import "../design/prompt-page.css";
import { Offered } from "./Offered";
import { Grow } from "./Parts";
import { VIEW_OPENS, type Reader, reader } from "./reader";
import { FixKey } from "./Start";
import { Message, RowView, type Whole, wholes } from "./Rows";
import { Told } from "./Told";
import { useHasRoom } from "./has-room";
import { Sheets } from "./Sheets";
import { Under } from "./Under";
import { WidgetLines } from "./Widgets";
import { tipOf } from "../model/tips";
import { heightOf } from "../model/widgets";
import { isCommand, keyed } from "../model/system";

const NONE: never[] = [];
const blockOf = ({ row }: Whole) => (row.kind === "block" ? row.block : null);
/** From the top of the dock to the end of the last message, with room for the number of agents. */
const OVER_DOCK = 48;
const UNDER_DOCK = 14;

export function Session({ at, desk, place, hasSide, hasTips }: {
  at: Conversation; desk: Desk; place: Place; hasSide: boolean; hasTips: boolean;
}) {
  useStore(at);
  // What waits for the owner belongs to the session, also when one of its agents asks.
  const home = useStore(at.inside?.of ?? at);
  const [dock, setDock] = useState<HTMLDivElement | null>(null);
  const read = useRef<Reader | null>(null);
  const [isAway, setAway] = useState(false);
  const [offers, setOffers] = useState(home.knownOffers);
  const [hasAsked, setAsked] = useState(false);
  const load = () => {
    void home.offers().then(setOffers, () => {}).then(() => setAsked(true));
    home.readUsual();
  };
  useEffect(load, [at, at.isNew ? at.root : null, desk.changes]);

  const need = home.stage.is === "needs" ? home.stage.need : null;
  const homeWidgets = useStore(home.widgets);
  useStore(home.slash);
  // Without room beside it, the plan is over the conversation, since the owner has to be able to answer it.
  const isRead = !useHasRoom() && home.isPlanInFront;
  const waitsForPlan = !!home.review || home.plan?.state === "waiting";
  const ask = need ? null : (home.asks[0] ?? homeWidgets.held);
  const crash = home.stage.is === "crashed" ? (home.stage.problem ?? new Problem("This session stopped without a word")) : null;

  const near = useMemo(() => ({ at, desk }), [at, desk]);
  const widgets = useStore(at.widgets);
  const hasWidgets = !at.inside && !at.isBlank;
  // What a view asks for comes after what the session does.
  const hasSites = !!useStore(home.mcpViews).asks && !need && !ask;
  const isQuiet = !!(need || ask || hasSites);
  // What waits for an answer stands in the place of the message field, unless the owner has something to write first.
  const card: { key: CardKey; title: string; code?: string | undefined } | null =
    need ? { key: "need", title: needTitle(need) }
    : ask ? { key: ask.order, title: ask.title, code: ask.command ?? ask.page }
    : hasSites ? { key: "sites", title: home.mcpViews.asks!.title } : null;
  const site = hasSites ? home.mcpViews.asks!.title : null;
  useLayoutEffect(() => {
    if (site !== null) home.stacks("sites");
  }, [home, site]);
  const isInPlace = !!card && home.isInPlace(card.key);
  const fold = () => card && home.folds(card.key);
  const isCovered = isRead || !!place.inspector;
  const cards = useRef<HTMLDivElement>(null);
  const { toField } = useKeyboard({
    at, home, place, cards, isCovered, card: isInPlace ? card.key : null, fold,
    leave: () => {
      if (need) home.dismissNeed();
      else if (ask) leaves(home, ask);
      else if (hasSites) home.mcpViews.answers(false);
    },
  });
  const line = <AttentionLine at={home} place={place} hasSide={hasSide} offers={offers} isHidden={isQuiet || !!place.inspector} />;
  const over = hasWidgets ? widgets.linesIn("top", "below_title") : NONE;

  return (
    <>
      {isRead && <PlanOver at={home} />}
      {/* It stays as it is behind the plan, so that it is where it was after it. */}
      <div className={isRead ? "behind" : ""} style={{ display: "contents" }} inert={isRead}>
      {over.length > 0 && (
        <div className="wgtop"><div className="col" style={{ margin: "0 auto" }}><WidgetLines at={at} places={["top", "below_title"]} side="up1" isQuiet={isQuiet} /></div></div>
      )}
      {!at.isBlank && <Talk desk={desk} place={place} at={at} above={over.reduce((sum, it) => sum + heightOf(it.line!.length), 0)} dock={dock} read={read} isAway={isAway} setAway={setAway} end={place.endCalls} />}
      {/* Before the field, so that its menus lie over it. */}
      {at.isBlank && (
        <div className="foot">
          {line}
          {hasTips && <p className="tip"><span>Tip:</span> {tipOf(at).map(({ text, isKey }, n) => <span key={n} className={isKey ? "kbd" : undefined}>{text}</span>)}</p>}
        </div>
      )}
      <div
        className="dock"
        style={{ position: "absolute", left: 0, right: 0, bottom: at.isBlank ? "calc(50% - 90px)" : UNDER_DOCK, pointerEvents: "none" }}
      >
        <div ref={setDock} className="col" style={{ margin: "0 auto", position: "relative", pointerEvents: "auto" }}>
          <button
            type="button" className="glass toend" aria-label="Go to the end" title="Go to the end"
            {...(isAway && !at.isBlank ? { "data-on": "" } : {})} onClick={() => read.current?.toEnd()}
          >
            <svg aria-hidden width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
              <path d="M8 3v10M3.600 8.700 8 13l4.400-4.300" />
            </svg>
          </button>
          <div className="pills">{!at.isBlank && line}<PlanButton at={home} /><FlowButton at={home} place={place} /><AgentsButton at={home} place={place} /></div>
          {hasWidgets && <WidgetLines at={at} places={["above_field"]} side="up1" isQuiet={isQuiet} />}
          <div ref={cards} style={{ display: "contents" }}>
            <Grow show={isQuiet || home.waitsLater.length > 0} className={`card ${isInPlace ? "whole" : ""}`}>
              {card && !isInPlace ? <FoldedCard title={card.title} code={card.code} open={() => place.toCard()} />
              : need ? <NeedCard at={home} need={need} />
              : ask ? <AskCard key={ask.order} at={home} ask={ask} count={home.asks.length} focus={place.cardCalls} write={fold} />
              : hasSites ? <SitesCard views={home.mcpViews} write={fold} />
              : home.waitsLater.length > 0 ? <LaterCard at={home} all={home.waitsLater} /> : null}
            </Grow>
          </div>
          <NoticesOffer at={desk.notices} />
          {crash && <Notice problem={crash} act="Open again" press={() => home.again()} />}
          {home !== at && home.notice && <Notice problem={home.notice} act="Close" press={() => home.say(null)} />}
          {at.notice && <Notice problem={at.notice} act="Close" press={() => at.say(null)} settings={at.noticeSettings} />}
          {!at.inside && at.unsent.map((it) => <Waiting key={it.id} at={at} what="Not sent" text={it.text} request={at.requestOf(it.id)} act="Send" press={() => at.sendUnsent(it.id)} />)}
          <PullsNear.Provider value={near}>{[
            ...at.queue.filter((it) => it.id !== at.joining?.id).map((it) => (
              <Waiting key={it.id} at={at} what={it.steering ? "Now" : "Next"} text={at.typedForWaiting(it)} names={sentRefs(at, at.typedForWaiting(it), at.namedByWaiting(it))} request={at.requestOf(it.id)} {...(at.inside ? {} : { act: "Take back", press: () => at.takeBack(it.id) })} />
            )),
            ...at.sending.flatMap((it) => (it.waits ? [<Waiting key={it.id} at={at} what={it.waits} text={it.text} names={sentRefs(at, it.text, saidIn(it.text, it.files))} request={at.requestOf(it.id)} />] : [])),
            ...(at.joining ? [<Waiting key="joining" at={at} what="Next" text="" request={at.joining.request} />] : []),
          ]}</PullsNear.Provider>
          {at.isBlank && (
            <div className="begin" style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 16, paddingBottom: 26 }}>
              <h2 style={{ margin: 0, fontSize: 24, lineHeight: "32px", fontWeight: 650, textAlign: "center", textWrap: "balance" }}>
                {at.isChat ? "New chat" : `New session in ${desk.nameOf(at.root)}`}
              </h2>
            </div>
          )}
          {!at.inside && !at.isBlank && <McpDock at={at} isAsking={isQuiet} />}
          <SaidLine at={home} />
          <Box at={at} desk={desk} place={place} offers={offers} isAsking={!!(need || (ask && !ask.isLater))} hasPlan={waitsForPlan && !at.inside} isCovered={isCovered} isAway={isInPlace} toField={toField} fold={fold} />
          {hasWidgets && <WidgetLines at={at} places={["below_field"]} side="dn1" isQuiet={isQuiet} />}
          <Under at={at} desk={desk} place={place} offers={offers} isReading={!offers && !hasAsked} load={load} />
          {hasWidgets && <WidgetLines at={at} places={["bottom"]} side="dn1" isQuiet={isQuiet} />}
        </div>
      </div>
      </div>
      {home.fixes && <FixKey at={home} server={desk.server} />}
      <Tip />
      <PullsNear.Provider value={near}><LinkCard /></PullsNear.Provider>
      <Sheets at={home} />
      <McpLink at={home} />
      <DictationDialog dictation={desk.dictation} host={desk.host} />
    </>
  );
}

const Notice = ({ problem, act, press, settings }: { problem: Problem; act: string; press: () => void; settings?: (() => void) | null }) => {
  const isDone = problem.code === "done";
  const isError = !isDone && problem.code !== "warning";
  return (
    <div className="notice in" role="status">
      {isDone ? <span style={{ color: "var(--ok)", display: "flex", height: 20, alignItems: "center" }}><Icon of="CHECK" /></span>
      : <span style={{ display: "flex", height: 20, alignItems: "center" }}><Ui of="triangle-alert" size={15} color={isError ? "var(--bad)" : "var(--need)"} /></span>}
      {isDone ? <span style={{ flex: 1, minWidth: 0 }}>{spelled(problem.message)}{problem.hint && <span style={{ display: "block", color: "var(--dim)" }}>{spelled(problem.hint)}</span>}</span>
      : <Told isError={isError} text={problem.message} hint={problem.hint} />}
      {settings && <button type="button" className="tx tink" onClick={settings}>Open System Settings</button>}
      <button type="button" className="tx" onClick={press}>{act}</button>
    </div>
  );
};

/** Says why before macOS asks, since that asks only once. */
function NoticesOffer({ at }: { at: Notices }) {
  useStore(at);
  if (!at.isOffered) return null;
  return (
    <div className="notice in" role="status">
      <Ui of="bell" color="var(--dim)" />
      <span style={{ flex: 1, minWidth: 0 }}>
        Servo can tell you when a session needs you or finishes
        <span style={{ display: "block", color: "var(--dim)" }}>macOS asks you once. You can change it in Settings.</span>
      </span>
      <button type="button" className="tx" onClick={() => at.decline()}>Not now</button>
      <button type="button" className="tx tink" onClick={() => void at.allow()}>Turn on</button>
    </div>
  );
}

/** What a command said, or what it is busy with. */
function SaidLine({ at }: { at: Conversation }) {
  const { said, running } = useStore(at.slash);
  if (!said) return null;
  const drawing = drawingOf(said.name);
  const canStop = said.isWorking && at.commands?.find((it) => it.name === running?.name)?.cancellable;
  return (
    <div key={said.name} className="saidl in" role="status">
      {said.isWorking ? <Icon of="SPIN" /> : "path" in drawing && (
        <span className={drawing.isSolid ? "solid" : ""} style={{ display: "flex" }}><Line d={drawing.path} size={15} color="var(--dim)" /></span>
      )}
      <span style={{ flex: 1, minWidth: 0 }}>{spelled(said.text)}</span>
      {canStop && <button type="button" className="tx tink" onClick={() => at.slash.stop()}>Stop</button>}
      {!said.isWorking && <button type="button" className="ib xs" aria-label="Close" onClick={() => at.slash.hush()}><Icon of="X" /></button>}
    </div>
  );
}

const Waiting = ({ at, what, text, names: others = [], request, act, press }: { at: Conversation; what: string; text: string; names?: Said[]; request?: Request | null; act?: string; press?: () => void }) => {
  const skills = skillsSaid(text, at.knownCommands);
  const names = [...others, ...skills].sort((a, b) => a.from - b.from);
  return <div className="waits" style={{ display: "flex", alignItems: "center", gap: 9, margin: "0 0 8px", padding: "4px 8px 4px 14px", borderRadius: 14, fontSize: 13, lineHeight: "26px" }}>
    <span style={{ color: `var(${{ Now: "--steer", Next: "--queue" }[what] ?? "--need"})`, fontWeight: 600 }}>{what}</span>
    {request ? <FixWaits request={request} /> : <span className="cut" style={{ flex: 1 }} title={text}><SaidText text={text} names={names} open={(it) => at.opens(it)} lead={skills[0]?.from === 0 ? null : leadOf(text, at.knownCommands)} size={14} isLine /></span>}
    {act && <button type="button" className="tx" onClick={press}>{act}</button>}
  </div>;
};

/** What was said, with its own scrolling. */
function Talk({ desk, place, at, above, dock, read, isAway, setAway, end }: {
  /** How high the widgets are that lie over its beginning. */
  above: number;
  desk: Desk; place: Place; at: Conversation; dock: HTMLDivElement | null; read: React.RefObject<Reader | null>;
  isAway: boolean; setAway: (is: boolean) => void; end: number;
}) {
  const transcript = useStore(at.transcript);
  const box = useRef<HTMLDivElement>(null);
  const knob = useRef<HTMLDivElement>(null);
  const under = useRef(128);
  const since = useSince(at);

  useLayoutEffect(() => {
    if (!dock) return;
    under.current = dock.offsetHeight + UNDER_DOCK + OVER_DOCK;
    const it = reader(box.current!, knob.current!, () => under.current, {
      away: setAway, top: () => at.loadOlder(),
    });
    read.current = it;
    const eye = new ResizeObserver(() => {
      under.current = dock.offsetHeight + UNDER_DOCK + OVER_DOCK;
      it.fit();
    });
    eye.observe(dock);
    return () => {
      eye.disconnect();
      it.stop();
      read.current = null;
      setAway(false);
    };
  }, [at, dock]);
  const all = useMemo(() => wholes(transcript.rows), [transcript.rows]);
  const begins = at.sending.filter((it) => !it.waits);
  // An automation said the first of them, so it stands in its card and not as the owner's.
  const isAutomatic = !at.inside && !transcript.hasOlder && at.session !== null && desk.row(at.session)?.source === "automation";
  const firstSaid = isAutomatic ? all.findIndex(({ row }) => row.kind === "block" && row.block.kind === "user") : -1;
  const task = firstSaid < 0 ? null : blockOf(all[firstSaid]!);
  useLayoutEffect(() => read.current?.fit(), [all, begins.length]);
  // A short first page may not fill the window, so nothing would scroll to ask for more.
  useEffect(() => {
    if (transcript.hasOlder && box.current!.scrollTop < 1200) at.loadOlder();
  }, [all]);
  const ends = useRef(end);
  useEffect(() => {
    if (end !== ends.current) read.current?.toEnd();
    ends.current = end;
  }, [end]);

  const { spending, failed, knownCommands: commands, handoffs } = at;
  // Each stands after what was there when it was handed off, or nowhere while that is not loaded.
  const handedAt = handoffs.map((it) => {
    const last = transcript.loaded.findLast(({ block }) => Date.parse(block.at ?? "") <= Date.parse(it.at));
    if (!last) return transcript.hasOlder ? -1 : 0;
    return Math.max(all.findLastIndex(({ row }) => row.order <= last.order), 0);
  });
  const began = at.browserSince === null ? -1 : all.findIndex(({ row }) => (row.kind === "fold" ? row.last : row.order) >= at.browserSince!);
  const lastWork = all.findLastIndex((it) => "inside" in it || it.row.block.kind === "command" || it.row.block.kind === "shell" || it.row.block.kind === "agent");
  const firstNew = since ? firstNewer(all.map((it) => it.row), since.newest) : -1;
  const near = useMemo(() => ({ at, desk }), [at, desk]);
  // A day begins with what the owner says on it, and the first one is only said when it is over. What comes before the
  // loaded part can be of the same day.
  const now = new Date().toISOString();
  const days = new Map<number, string>();
  let day: string | null = transcript.hasOlder ? null : now;
  all.forEach((it, n) => {
    const block = blockOf(it);
    if (block?.kind !== "user" || !block.at) return;
    if (day !== null && !Words.isSameDay(day, block.at)) days.set(n, Words.dayLine(block.at));
    day = block.at;
  });
  // What was just sent has its line already, so that nothing moves when Servo has it.
  const beginsDay = begins.length > 0 && day !== null && !Words.isSameDay(day, now);
  return (
    <PullsNear.Provider value={near}>
      <div ref={box} className="scroll read" style={{ position: "absolute", inset: 0, overflow: "auto" }}>
        <div
          className="col" role="log" aria-label="Conversation"
          style={{ margin: "0 auto", paddingTop: 80 + above, display: "flex", flexDirection: "column", gap: 22 }}
          onClickCapture={(event) => {
            const button = (event.target as Element).closest("button[aria-expanded],summary");
            // Code opens above its button, and then its first lines are what stays.
            const held = button?.matches(".cbm[aria-expanded=false]") ? button.parentElement : button;
            if (held) read.current?.keep(held, button?.matches(".mvf") ? VIEW_OPENS : undefined);
          }}
        >
          {isAutomatic && <FromAutomation desk={desk} place={place} id={at.session!} task={task?.kind === "user" ? task : null} />}
          {at.isComing && !all.length && !begins.length && <ComingTalk />}
          {all.flatMap((it, n) => {
            const { row } = it;
            const block = blockOf(it);
            const cost = block?.kind === "turn_end" && spending ? at.costOf(block) : null;
            const view = n !== firstSaid && (
              <RowView
                key={row.isNow ? "now" : row.id} whole={it} at={at} known={block?.kind === "user" && /^(\/|<skill)/u.test(block.message) ? commands : null} beside={block?.kind === "user" && block.message.includes("@terminal") ? at.besideOf(row.order) : null} canUndo={n < lastWork && !at.inside} cost={cost === null ? null : Words.cost(cost)}
                remedies={failed?.order === row.order ? failed.remedies : NONE}
                next={at.hasNewKey && failed?.order === row.order ? "tryAgain" : null} level={transcript.detail.commands}
                reply={() => replyBefore(all, n)}
              />
            );
            return [
              days.has(n) && <div key={`day${row.order}`} className="day" role="separator"><span>{days.get(n)}</span></div>,
              n === firstNew && <div key="since" className="since" role="separator"><span>New since {since!.time}</span></div>,
              view,
              ...handoffs.filter((_, h) => handedAt[h] === n).map((one) => <HandoffCard key={one.id} it={one} at={at} />),
              n === began && <FirstPage key="first" at={at} />,
            ];
          })}
          {beginsDay && <div className="day" role="separator"><span>Today</span></div>}
          {begins.map((it) => {
            const request = at.requestOf(it.id);
            return request ? <FixCard key={it.id} request={request} at={at} /> : <Message key={it.id} at={at} known={commands} text={it.text} sent={it.files} open={(one) => at.opens(one)} nameOf={(tag) => at.markedAs(tag)} />;
          })}
        </div>
        <div className="past" aria-hidden />
      </div>
      <FindInTalk at={at} box={box} read={read} rows={transcript.rows} />
      <div ref={knob} className="knob" aria-hidden data-away={isAway} />
    </PullsNear.Provider>
  );
}

/** The page that Servo opened first, which leads to the browser. */
function FirstPage({ at }: { at: Conversation }) {
  const { first } = useStore(at.browser!);
  if (!first) return null;
  return (
    <button type="button" className="cvl" onClick={() => at.opensFirst()}>
      <span className="ci"><SiteIcon of={first.icon} size={first.icon ? 32 : 17} /></span>
      <b className="cut">{spelled(first.name)}</b><span className="cut">{spelled(shortAddress(first.address))}</span>
      <span className="cgo"><Icon of="CHEV" /></span>
    </button>
  );
}

/** The shape of a conversation: what was asked, and an answer. */
const ComingTalk = () => (
  <Coming label="Reading the conversation" className="skv">
    <Bar w="46%" h={44} r={18} />
    <div><Bar w="94%" /><Bar w="88%" /><Bar w="61%" /></div>
    <div><Bar w={190} /></div>
    <div><Bar w="90%" /><Bar w="72%" /></div>
  </Coming>
);

/** The replies right before the end of a turn, as they were written. */
function replyBefore(all: ReturnType<typeof wholes>, at: number): string {
  const texts: string[] = [];
  for (let n = at - 1; n >= 0; n -= 1) {
    const { row } = all[n]!;
    if (row.kind !== "block" || row.block.kind !== "reply") break;
    texts.unshift(row.block.markdown);
  }
  return texts.join("\n\n");
}

/** What came while the owner was in another window. It stands until they say something. */
function useSince(at: Conversation): { newest: number; time: string } | null {
  const [since, setSince] = useState<{ newest: number; time: string } | null>(null);
  const sent = at.sentCount;
  useEffect(() => setSince(null), [at, sent]);
  useEffect(() => {
    const left = () =>
      setSince({
        newest: at.transcript.newest ?? 0,
        time: new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }),
      });
    window.addEventListener("blur", left);
    return () => window.removeEventListener("blur", left);
  }, [at]);
  return since;
}

/** Whether the field shows three lines or more, however they came to be. */
function useIsLong(own: React.RefObject<HTMLElement | null>): boolean {
  const [isLong, setLong] = useState(false);
  useEffect(() => {
    const it = own.current!.querySelector<HTMLElement>(".mdin")!;
    const eye = new ResizeObserver(() => setLong(it.offsetHeight >= 12 + 3 * 22 - 2));
    eye.observe(it);
    return () => eye.disconnect();
  }, []);
  return isLong;
}

/** Since the last key, how long a card that comes waits behind the message that is being written, in milliseconds. */
const WRITES = 4000;
/** What takes letters itself. */
const TAKES = "input,textarea,select,[contenteditable=true],.tscr,iframe,[role=application]";

/**
 * Who has the keyboard: the card that stands in the place of the message field, or the field. What the owner types after a click in the
 * conversation goes there too. `leave` is what Escape does to the card.
 */
function useKeyboard(it: {
  at: Conversation; home: Conversation; place: Place; cards: React.RefObject<HTMLDivElement | null>; isCovered: boolean; card: CardKey | null; fold: () => void; leave: () => void;
}) {
  const now = useRef(it);
  now.current = it;
  const { at, home, place, card } = it;
  const toField = useRef<() => void>(null);
  const toCard = () => now.current.cards.current?.querySelector<HTMLElement>(".ask")?.focus({ preventScroll: true });
  // A card that is new can't be focused before it began to grow.
  const toNewCard = () => requestAnimationFrame(() => isFree() && now.current.card !== null && !document.activeElement?.closest(".ask:not([inert] *)") && toCard());
  const isFree = () => {
    const { activeElement: on } = document;
    return !on || on === document.body || !on.isConnected || (!!on.closest(".dock") && (!on.matches(TAKES) || !on.getClientRects().length || !!on.closest("[inert]")));
  };
  const was = useRef(card);
  useEffect(() => {
    const before = was.current;
    was.current = card;
    if (isNaming() || isInList() || now.current.isCovered || !isFree()) return;
    if (card !== null) toNewCard();
    else if (before !== null) toField.current?.();
  }, [card]);
  useEffect(() => {
    if (card !== null && !isNaming() && !isInList()) requestAnimationFrame(() => !isInList() && toCard());
  }, [at, place.fieldCalls]);
  // The shortcut opens what is one line too. The card gives the keyboard to its first button.
  const calls = useRef(place.cardCalls);
  useEffect(() => {
    if (calls.current === place.cardCalls) return;
    calls.current = place.cardCalls;
    home.folds(null);
    if (!home.asks.length && home.waitsLater[0]) home.opensLater(home.waitsLater[0]);
    // One that was there gives it to the button itself.
    requestAnimationFrame(() => now.current.cards.current?.querySelector<HTMLElement>(".ask :is(button.ch, button.choice)")?.focus());
  }, [place.cardCalls]);
  // Something else than the keyboard wrote a message, which has to be seen.
  const draft = useRef({ at, text: at.draft });
  useEffect(() => {
    const last = draft.current;
    draft.current = { at, text: at.draft };
    if (card !== null && last.at === at && at.draft && last.text !== at.draft) now.current.fold();
  }, [at, at.draft]);
  useEffect(() => {
    let isBeside = false;
    const press = (event: Event) => { isBeside = event.target instanceof Element && !!event.target.closest(".slot.panel"); };
    const key = (event: KeyboardEvent) => {
      const { card, cards, isCovered, leave } = now.current;
      if (event.defaultPrevented || isCovered || document.querySelector("dialog[open],.veil,.pal")) return;
      // Another handler can have closed what had the keyboard, which the key was for.
      const on = event.target instanceof Element ? event.target : null;
      const isOnCard = !!on && !!cards.current?.contains(on);
      const isLoose = !on || on === document.body;
      if (event.key === "Escape") {
        if (card === null || event.isComposing || !(isOnCard || (isLoose && !isBeside))) return;
        event.preventDefault();
        // Words that were begun are not thrown away by the first press.
        if (on?.matches("textarea,input") && (on as HTMLInputElement).value) return toCard();
        return event.repeat ? undefined : leave();
      }
      if (event.metaKey || event.ctrlKey || event.key.length !== 1 || event.key === " " || on?.matches(TAKES)) return;
      if (!isLoose && !on!.closest("main")) return;
      if (isLoose && isBeside) return;
      // The letter itself goes where the keyboard is by then.
      if (card === null) toField.current?.();
      else cards.current?.querySelector<HTMLElement>(".qcom")?.focus();
    };
    window.addEventListener("pointerdown", press, true);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("pointerdown", press, true);
      window.removeEventListener("keydown", key);
    };
  }, []);
  return { toField };
}

function Box({ at, desk, place, offers, isAsking, hasPlan, isCovered, isAway, toField, fold }: {
  at: Conversation; desk: Desk; place: Place; offers: Servo.ModelOffers | null; isAsking: boolean; hasPlan: boolean; isCovered: boolean;
  /** A card has its place. */
  isAway: boolean;
  /** Gives the keyboard to the field. */
  toField: React.RefObject<(() => void) | null>;
  fold: () => void;
}) {
  const own = useRef<HTMLDivElement>(null);
  const folds = useRef(fold);
  folds.current = fold;
  const field = useRef<FieldHandle>(null);
  const inline = useRef<FieldHandle>(null);
  const box = useRef<HTMLDivElement>(null);
  const isLong = useIsLong(box);
  const [isPage, setPage] = useState(false);
  const both = (it: FieldHandle | null) => { inline.current = it; if (!isPageNow.current) field.current = it; };
  const isPageNow = useRef(false);
  isPageNow.current = isPage;
  const isAwayNow = useRef(isAway);
  isAwayNow.current = isAway;
  const isCoveredNow = useRef(isCovered);
  isCoveredNow.current = isCovered;
  const before = useRef<KeptField | null>(null);
  const dictation = useStore(desk.dictation);
  useEffect(() => {
    const press = (event: KeyboardEvent) => {
      if (!isKeyOf("larger", event) || document.querySelector("dialog[open]")) return;
      event.preventDefault();
      event.stopPropagation();
      toggles.current();
    };
    window.addEventListener("keydown", press, true);
    return () => window.removeEventListener("keydown", press, true);
  }, []);
  // A question takes the place of both sizes of the field. The draft stays.
  useEffect(() => {
    if (isAway && isPageNow.current) shrinks();
  }, [isAway]);
  // What is said goes on in the other size.
  const isSpoken = useRef(false);
  const leavesSpeech = () => {
    isSpoken.current = (field.current?.spokenTo() ?? null) !== null;
    field.current?.leavesSpeech();
  };
  useLayoutEffect(() => {
    if (isSpoken.current) field.current?.beginsSpeech(at.draft);
    isSpoken.current = false;
  }, [isPage]);
  const grows = () => {
    leavesSpeech();
    before.current = inline.current!.kept();
    setPage(true);
  };
  const shrinks = () => {
    leavesSpeech();
    const page = field.current;
    if (page && page !== inline.current) inline.current!.takesOver(page.kept());
    field.current = inline.current;
    setPage(false);
  };
  const closes = () => { shrinks(); inline.current?.focus(); };
  const toggles = useRef(() => {});
  toggles.current = () => { if (isPageNow.current) closes(); else if (!isAwayNow.current && !isCoveredNow.current) grows(); };
  const lit = useRef<HTMLSpanElement>(null);
  const lamp = useRef<ReturnType<typeof twins> | null>(null);
  const typedAt = useRef(-Infinity);
  const [isOver, setOver] = useState(false);
  const [pick, setPick] = useState(() => Math.floor(Math.random() * 1000));
  const { isWorking, draft } = at;
  const { press: dictate, isSaying } = useDictation(at, dictation, field, isCovered || isAway);
  const home = at.inside?.of ?? at;
  const isBang = isShell(draft) && !at.inside;
  const isEmpty = !draft.trim() ? !at.marks.length : draft.trim() === "!";
  // Waiting for the owner is not work.
  const mode = (isWorking || (at.sending.length > 0 && at.stage.is !== "crashed")) && !isAsking ? "working" : null;
  const now = useRef({ mode, isEmpty, offers });
  now.current = { mode, isEmpty, offers };
  // What can be named in a message. Each kind of thing is a source of its own.
  const [finder] = useState(() => new Finder([
    // An agent is only told words, so no command runs from here.
    commandsSource(() => (at.inside ? [] : commandOffers(desk.commandsFor(at), (name) => at.run(name), desk.saysAllFor(at))), at.inside ? "Commands run in the session, not in an agent" : undefined),
    skillsSource(() => (at.inside ? null : desk.commandsFor(at))), filesSource((typed) => at.findNames(typed), iconUrlOf), numbersSource(() => at.numbers(), (typed) => at.onPage(typed)), sessionsSource((typed) => at.findSessions(typed)),
    valuesSource({
      efforts: () => at.efforts(now.current.offers), setEffort: (effort) => void at.set({ effort }),
      complete: (command, typed) => at.complete({ kind: "arguments", command, typed }),
    }),
  ], (text, caret) => field.current?.write(text, caret)));
  useStore(finder);
  const refs = useMemo(() => new Refs(at), [at]);
  useStore(refs);
  useStore(at.repository);
  useEffect(() => refs.reads(draft), [refs, draft]);
  const opens = (it: Mention) => at.opens(it);
  // A list that is open gets what is found meanwhile.
  const { listed } = at;
  useEffect(() => {
    if (!at.inside) void at.reads();
  }, [at, finder.source]);
  useEffect(() => {
    if (finder.isOpen) finder.more();
  }, [listed]);
  // It was typed already when `change` ran, so this is for what came from elsewhere.
  useLayoutEffect(() => finder.got(draft), [draft]);

  useEffect(() => {
    // The second press of a double click may already have begun a new name.
    if (!isNaming() && !isInList()) field.current?.focus();
  }, [at, place.fieldCalls]);
  // The terminal can have sent more meanwhile.
  useEffect(() => {
    const read = () => desk.prompts.read();
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [at]);
  useEffect(() => {
    at.putsNames = (names) => field.current!.insert(names);
    at.toField = () => {
      // What comes next is for a message.
      folds.current();
      requestAnimationFrame(() => field.current?.focus());
      field.current?.focus();
    };
    home.isWriting = () => dictation.isOn || (!!at.draft.trim() && performance.now() - typedAt.current < WRITES && !!own.current?.contains(document.activeElement));
    at.dictates = dictate;
    const stop = desk.host.drops((files) => at.attach(files), setOver);
    return () => {
      at.putsNames = null;
      at.toField = null;
      home.isWriting = null;
      at.dictates = null;
      setOver(false);
      stop();
    };
  }, [at]);
  useEffect(() => setPick((n) => n + 1), [isWorking]);
  useEffect(() => {
    const calm = matchMedia("(prefers-reduced-motion:reduce)");
    const it = twins(
      lit.current!,
      () => now.current.mode ?? (performance.now() - typedAt.current < 550 ? "typing" : now.current.isEmpty ? "idle" : "rest"),
      () => calm.matches,
    );
    lamp.current = it;
    const eye = new ResizeObserver(it.kick);
    eye.observe(lit.current!);
    return () => {
      eye.disconnect();
      it.stop();
    };
  }, []);
  useEffect(() => lamp.current?.kick(), [mode, isEmpty]);
  // The owner is asked something else than what they were saying.
  useEffect(() => {
    if (isAway) dictation.stop();
  }, [isAway]);
  useLayoutEffect(() => {
    toField.current = () => field.current?.focus();
    const eye = new ResizeObserver(() => {
      const { offsetHeight: height, parentElement: dock } = own.current!;
      if (height) dock!.style.setProperty("--fh", `${height}px`);
    });
    eye.observe(own.current!);
    return () => eye.disconnect();
  }, []);
  // It was there from the start, or comes back from behind a card.
  const wasAway = useRef(isAway);
  if (isAway) wasAway.current = true;

  const hour = new Date();
  const hint =
    dictation.phase === "settles" ? "Finishing the last words"
    : dictation.isOn ? (dictation.isLoading ? "Loading the model, keep talking" : "Listening")
    : at.inside ? `Message ${spelled(at.title ?? "the agent")}`
    : hasPlan ? "Ask about the plan"
    : at.isBlank && at.isChat ? Words.curious(pick)
    : at.isBlank ? Words.opener(hour.getHours(), hour.getDay() % 6 === 0, pick)
    : Words.nudge(isWorking, pick);
  const stops = isWorking && !isAsking && isEmpty;
  const send = (way?: "steer" | "queue") => {
    // The last words can be read first.
    if (dictation.isOn) return dictation.stop();
    if (isEmpty) return;
    at.send(way);
  };
  const isHeld = useCommandKey();
  /** What the message does while a turn runs, which the button shows by its color. */
  const way = !isWorking || isEmpty || isBang || at.inside ? null : isHeld ? otherWay(at.usualWay) : at.usualWay;
  const help = keyed(
    stops ? withHint(at.inside ? "Stop this agent" : "Stop", "stop")
    : isBang ? "Run  ⏎"
    : !isWorking || at.inside ? "Send  ⏎"
    : at.usualWay === "steer" ? "Send into this turn  ⏎, or after it  ⌘⏎"
    : "Send after this turn  ⏎, or into it  ⌘⏎");
  const changes = (text: string, caret: number, how: How | "undone") => {
    if (!isSaying.current) dictation.stop();
    typedAt.current = performance.now();
    lamp.current?.kick();
    if (how === "pasted") finder.got(text);
    else finder.look(text, caret);
    at.write(text, how);
  };
  return (
    <div ref={own} className={`fplace ${wasAway.current && !isAway ? "back" : ""}`} hidden={isAway}>
    <div ref={box} className={`fbox ${mode ? "busy" : ""} ${isEmpty ? "" : "txt"} ${isBang ? "bang" : ""}`}>
      {!isPage && <Offered finder={finder} />}
      <span className="glass drophere" role="status" {...(isOver && at.takesFiles ? { "data-on": "" } : {})}>
        {isOver && at.takesFiles && <><Ui of="paperclip" size={14} />Drop to attach</>}
      </span>
      <div
        className="glass field" style={{ borderRadius: 24, padding: 7, cursor: "text" }}
        onMouseDown={(event) => {
          if ((event.target as Element).closest("button,.mdin")) return;
          event.preventDefault();
          field.current?.focus();
        }}
      >
        <span ref={lit} className="lit" aria-hidden>{Array.from({ length: 12 }, (_, n) => <i key={n} />)}</span>
        <AttachedRow at={at} />
        {(isLong && !isBang) && <button type="button" className="ib rd widen" aria-label="Make it larger" title={withHint("Make it larger", "larger")} onClick={grows}><Line d={WIDE} size={15} /></button>}
        {isPage && <PromptPage
          from={box} field={field} before={before.current} hint={dictation.isOn || dictation.phase === "settles" ? hint : "Write your message"} close={closes} offered={<Offered finder={finder} />} attached={<AttachedRow at={at} />}
          attach={() => void at.chooseFiles()} send={() => { send(); closes(); }} isEmpty={isEmpty} way={way ?? ""}
          mic={<Microphone dictation={dictation} press={dictate} isEmpty={!draft} />}
          text={draft} named={refs.named} shows={(it, one) => showsMention(it, one, at)} open={opens} pasted={(data) => pastes(at, desk, data)}
          list={finder.isOpen ? "offered" : undefined} moved={(caret) => finder.look(draft, caret)} pressed={(event) => {
            if (finder.press(event)) return true;
            if (event.key !== "Escape" || !dictation.isOn) return false;
            dictation.cancel();
            return true;
          }}
          change={changes}
        />}
        <div className="frow" style={{ display: "flex", alignItems: "flex-end", gap: 6 }}>
          {isBang ? <span className="bch"><Ui of="terminal" size={15} /><b>Shell</b></span> : <Plus at={at} field={field} />}
          <Field
            handle={both} text={draft} hint={hint}
            list={finder.isOpen ? "offered" : undefined} moved={(caret) => finder.look(draft, caret)}
            named={refs.named} shows={(it, one) => showsMention(it, one, at)} open={opens} pasted={(data) => pastes(at, desk, data)}
            change={changes}
            press={(event) => {
              if (finder.press(event)) return true;
              if (event.key === "Escape") {
                if (dictation.isOn) {
                  dictation.cancel();
                  return true;
                }
                if (at.notice) at.say(null);
                else if (at.slash.said && !at.slash.said.isWorking) at.slash.hush();
                else at.stop();
                return true;
              }
              const by = { ArrowUp: -1, ArrowDown: 1 }[event.key] as -1 | 1 | undefined;
              if (by && !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey)
                return field.current!.isOnEdge(by, at.isRecalled) && at.recalls(by);
              if (event.key !== "Enter" || event.shiftKey || event.altKey) return false;
              send(isCommand(event) ? otherWay(at.usualWay) : undefined);
              return true;
            }}
          />
          <Microphone dictation={dictation} press={dictate} isEmpty={!draft} />
          <button
            type="button" className={`send ${stops ? "stop" : isEmpty ? "quiet" : (way ?? "")}`} aria-label={stops ? (at.inside ? "Stop this agent" : "Stop the turn") : "Send"}
            title={help} aria-disabled={isEmpty && !stops} onClick={(event) => (stops ? at.stop() : send(isCommand(event) ? otherWay(at.usualWay) : undefined))}
          >
            <span className="i1"><Icon of="UP" /></span><span className="i2"><Icon of="STOP" /></span>
          </button>
        </div>
      </div>
    </div>
    </div>
  );
}

/** Whether the key is held that shortcuts have. */
function useCommandKey(): boolean {
  const [isHeld, setHeld] = useState(false);
  useEffect(() => {
    // The key can also go up while another app is in front.
    const look = (event: Event) => {
      if (event instanceof KeyboardEvent || event.target === window) setHeld(event instanceof KeyboardEvent && isCommand(event));
    };
    const all = ["keydown", "keyup", "blur"];
    for (const it of all) window.addEventListener(it, look, true);
    return () => all.forEach((it) => window.removeEventListener(it, look, true));
  }, []);
  return isHeld;
}

/** Attach the files that were copied. Text that comes with a picture, such as its address, is not what was meant. */
function pastes(at: Conversation, desk: Desk, data: DataTransfer): boolean {
  const files = [...data.files];
  if (!files.length) return false;
  void (async () => {
    // From the Finder they are files that Servo reads by their paths. A copied picture has only its bytes.
    const paths = await desk.host.copiedFiles().catch(() => []);
    if (paths.length) return at.attach(paths.map((path) => ({ path })));
    at.attach(await Promise.all(files.map(async (it) => ({ name: it.name, bytes: new Uint8Array(await it.arrayBuffer()) }))));
  })();
  return true;
}

/** What can be added to a message, or started from here. */
function Plus({ at, field }: { at: Conversation; field: React.RefObject<FieldHandle | null> }) {
  const [isOpen, setOpen] = useState(false);
  const own = useRef<HTMLSpanElement>(null);
  const { draft } = at;
  // A command and a shell line begin a message, so they are only offered for an empty one.
  const isFree = !draft.trim();
  const type = (text: string) => () => field.current?.write(text, text.length);
  const space = draft && !/\s$/.test(draft) ? " " : "";
  const all: { name: string; icon: React.ComponentProps<typeof Ui>["of"]; act: () => void; isOff?: boolean }[] = [
    { name: "File or image", icon: "paperclip", act: () => void at.chooseFiles() },
    { name: "Mention a file or agent", icon: "at-sign", act: type(`${draft}${space}@`) },
    { name: "Use a skill", icon: "book-open", act: type("/"), isOff: !isFree },
    { name: "Run a shell command", icon: "square-terminal", act: type("!"), isOff: !isFree },
    { name: "Ask a side question", icon: "message-circle-question-mark", act: () => at.slash.showSide(), isOff: at.isBlank },
  ];
  const items = at.inside ? all.filter((it) => it.icon === "at-sign") : all;
  return (
    <>
      {/* Glass keeps what is fixed inside of itself, so the veil is beside the field and not in it. */}
      {isOpen && createPortal(
        <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => setOpen(false)} />,
        own.current!.closest(".col")!,
      )}
      <span ref={own} className="plus">
        <button type="button" className={`ib rd ${isOpen ? "on" : ""}`} aria-label="Add to the message" title="Add to the message" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}><Icon of="PLUS" /></button>
        <div className={`glass pop bl ${isOpen ? "on" : ""}`} role="group" aria-label="Add to the message" inert={!isOpen}>
          {items.map((it) => (
            <button
              key={it.name} type="button" className="opt" disabled={it.isOff}
              onClick={() => {
                setOpen(false);
                it.act();
              }}
            ><Ui of={it.icon} size={15} color="var(--dim)" />{it.name}</button>
          ))}
        </div>
      </span>
    </>
  );
}
