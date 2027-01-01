import { type ReactNode, type RefObject, createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import { type PullLink, reviewOf, standingOf } from "../model/pull-links";
import { type Pulls, isPending, lookOf } from "../model/pulls";
import { spelled } from "../model/seen";
import { Store, useStore } from "../model/store";
import { ago } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Ui } from "./icons";
import { OpenLink } from "./Rich";

/** Links to pull requests in a conversation: a number in a sentence, a row where one has a line for itself, and a card under the pointer. */

/** Where links to pull requests show as such. Elsewhere they are links like all others. */
export const PullsNear = createContext<{ at: Conversation; desk: Desk } | null>(null);

/** The repository of `link`, when Servo can see its pull requests, and what a click does. */
function useNear(link: PullLink): { pulls: Pulls | null; isOwn: boolean; go: () => void } {
  const { at, desk } = useContext(PullsNear)!;
  const openLink = useContext(OpenLink);
  useStore(desk);
  const own = useStore(at.repository);
  const pulls = at.pullsIn(link.repository);
  useStore(pulls ?? own);
  const isOwn = pulls === own;
  return {
    pulls, isOwn,
    go: () => {
      tips.hide();
      if (isOwn) at.showsPull(link.number);
      else openLink(link.url);
    },
  };
}

/** Read it once it is in view, and again while it is there and can still change. */
function useRead(it: RefObject<Element | null>, pulls: Pulls | null, number: number, isLive: boolean) {
  useEffect(() => {
    if (!pulls) return;
    let stop = () => {};
    const eye = new IntersectionObserver((all) => {
      stop();
      stop = all.at(-1)!.isIntersecting ? pulls.follow(number, () => isLive && isPending(pulls.mark(number)?.state ?? "")) : () => {};
    });
    eye.observe(it.current!);
    return () => {
      eye.disconnect();
      stop();
    };
  }, [pulls, number, isLive]);
}

const numberOf = (link: PullLink, isNear: boolean) => `${isNear ? "" : link.repository.split("/")[1]}#${link.number}`;
/** Whether it is of the repository that the session works in, as far as that is known. */
const isNear = (link: PullLink, at: Conversation) => link.repository.toLowerCase() === at.repository.name?.toLowerCase();

function looksOf(pulls: Pulls | null, number: number) {
  const mark = pulls?.mark(number) ?? null;
  return { mark, ...(mark ? lookOf(mark.state) : { ...lookOf("open"), color: "var(--dim)", name: "" }) };
}

/** In a sentence: the icon of its state, and its number. */
export function PullRef({ link }: { link: PullLink }) {
  const { at } = useContext(PullsNear)!;
  const { pulls, go } = useNear(link);
  const own = useRef<HTMLAnchorElement>(null);
  useRead(own, pulls, link.number, false);
  const { mark, icon, color, name } = looksOf(pulls, link.number);
  const number = numberOf(link, isNear(link, at));
  useEffect(() => () => tips.leaves(link), []);
  return (
    <a
      ref={own} className="lkp" href={link.url} rel="noreferrer" aria-label={["Pull request " + number, mark && spelled(mark.title), name.toLowerCase()].filter(Boolean).join(", ")}
      title={pulls ? undefined : link.url} {...hoverOf(link, pulls)}
      onClick={(event) => {
        event.preventDefault();
        go();
      }}
    >
      <Ui of={icon} size={16} color={color} /><span className="lkt">{number}</span>
    </a>
  );
}

/** Links that each have a line for themselves. Without an answer to come, `children` stands for them. */
export function PullBox({ links, children }: { links: PullLink[]; children: ReactNode }) {
  const { at, desk } = useContext(PullsNear)!;
  useStore(desk);
  useStore(at.repository);
  if (!links.some((it) => at.pullsIn(it.repository))) return children;
  return <div className="lkb">{links.map((it, n) => <PullRow key={n} link={it} />)}</div>;
}

function PullRow({ link }: { link: PullLink }) {
  const { at } = useContext(PullsNear)!;
  const { pulls, go } = useNear(link);
  const own = useRef<HTMLButtonElement>(null);
  useRead(own, pulls, link.number, true);
  useEffect(() => () => tips.leaves(link), []);
  const { mark, icon, color } = looksOf(pulls, link.number);
  const page = pulls?.page(link.number);
  const pull = page?.pull;
  const isComing = !!pulls && !pull && !page?.problem;
  const end = pull ? standingOf(pull.summary) : null;
  const number = numberOf(link, isNear(link, at));
  const title = mark ? spelled(mark.title) : "Pull request";
  return (
    <button ref={own} type="button" className="lkr" aria-label={[`Pull request ${number}`, mark && title, end?.text].filter(Boolean).join(", ")} {...hoverOf(link, pulls)} onClick={go}>
      <Ui of={icon} size={16} color={color} />
      {mark || !isComing ? <span className="cut">{title}</span> : <Wait w={190} />}
      <span className="lkn">{number}</span>
      <span className="lke">{end ? <span className={end.isBad ? "bad" : ""}>{end.text}</span> : isComing && <Wait w={48} />}</span>
      {(pull || isComing) && <span className="lkq">{pull ? <Changed of={pull} /> : <Wait w={52} />}</span>}
    </button>
  );
}

const Wait = ({ w }: { w: number }) => <span className="soon"><span aria-hidden className="sk"><Bar w={w} /></span></span>;
const Changed = ({ of }: { of: { added: number; removed: number } }) => (
  <><span className="lka">+{of.added.toLocaleString()}</span><span className="lkd">−{of.removed.toLocaleString()}</span></>
);

// The card

const WAIT = 250;
const STAYS = 160;
/** When it is read, so that it is mostly there once the card opens. */
const READS = 80;
const GAP = 6;
const EDGE = 8;

class Tips extends Store {
  over: { it: Element; link: PullLink; pulls: Pulls } | null = null;
  private timers: ReturnType<typeof setTimeout>[] = [];
  stays = () => {
    this.timers.forEach(clearTimeout);
    this.timers = [];
  };
  enter(it: Element, link: PullLink, pulls: Pulls) {
    this.stays();
    this.timers = [
      setTimeout(() => pulls.readAhead(link.number), READS),
      setTimeout(() => {
        if (!it.isConnected) return;
        this.over = { it, link, pulls };
        this.changed();
      }, WAIT),
    ];
  }
  leave = () => {
    this.stays();
    this.timers = [setTimeout(this.hide, STAYS)];
  };
  hide = () => {
    this.stays();
    if (!this.over) return;
    this.over = null;
    this.changed();
  };
  /** The link is gone, as when another session is shown. */
  leaves(link: PullLink) {
    if (this.over?.link === link) this.hide();
  }
}
const tips = new Tips();

/** One that Servo can't see has nothing for a card. */
const hoverOf = (link: PullLink, pulls: Pulls | null) => (pulls ? {
  onMouseEnter: (event: React.MouseEvent) => tips.enter(event.currentTarget, link, pulls), onMouseLeave: tips.leave,
} : {});

/** What a link leads to, under it, or over it where there is no room. The pointer may go onto it. */
export function PullCard({ me }: { me: string | null }) {
  const { over } = useStore(tips);
  return over && createPortal(<Card key={`${over.link.url}`} {...over} me={me} />, document.querySelector(".sv")!);
}

const SAYS: Record<string, string> = { draft: "Draft, opened", merged: "Merged", closed: "Closed" };

function Card({ it, link, pulls, me }: { it: Element; link: PullLink; pulls: Pulls; me: string | null }) {
  useStore(pulls);
  const own = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState({ left: 0, top: 0 });
  const { pull, problem } = pulls.page(link.number);
  const { mark, icon, color } = looksOf(pulls, link.number);
  useLayoutEffect(() => {
    const card = own.current!;
    const room = card.offsetParent!.getBoundingClientRect();
    const box = it.getClientRects()[0];
    if (!box) return tips.hide();
    const isOver = box.bottom + GAP + card.offsetHeight > room.bottom - EDGE;
    setAt({
      left: Math.max(EDGE, Math.min(box.left - room.left - 4, room.width - card.offsetWidth - EDGE)),
      top: (isOver ? box.top - GAP - card.offsetHeight : box.bottom + GAP) - room.top,
    });
  }, [it, !!pull, problem]);
  useEffect(() => {
    window.addEventListener("scroll", tips.hide, true);
    return () => window.removeEventListener("scroll", tips.hide, true);
  }, []);
  const { checks } = pull?.summary ?? {};
  const review = pull && reviewOf(pull, me);
  const when = pull && Date.parse((isPending(pull.summary.state) ? pull.created_at : pull.closed_at) ?? "");
  const since = when ? ago(when) : null;
  return (
    <div ref={own} className="glass lkc" role="tooltip" aria-label="About this pull request" style={at} onMouseEnter={tips.stays} onMouseLeave={tips.leave}>
      <b>{mark ? spelled(mark.title) : "Pull request"} <span className="lkn">#{link.number}</span></b>
      {pull ? (
        <>
          <p><Ui of={icon} size={16} color={color} />{SAYS[pull.summary.state] ?? "Opened"}{since && (since === "now" ? " just now" : ` ${since} ago`)}</p>
          <dl>
            <div><dt>Checks</dt><dd>
              {checks!.failed > 0 && <span className="bad">{checks!.failed} failed</span>}
              {checks!.running > 0 && <span>{checks!.running} running</span>}
              {checks!.passed > 0 && <span>{checks!.passed} passed</span>}
              {checks!.failed + checks!.running + checks!.passed === 0 && <span>None</span>}
            </dd></div>
            {review && <div><dt>Review</dt><dd><span className="cut">{review}</span></dd></div>}
            <div><dt>Branch</dt><dd><span className="cut">{spelled(pull.summary.branch)}</span><span className="lkq"><Changed of={pull} /></span></dd></div>
          </dl>
        </>
      ) : problem ? <p>{spelled(problem)}</p> : (
        <Coming label="Reading the pull request" className="lkw">{[120, 210, 150, 230].map((w) => <div key={w}><Bar w={w} /></div>)}</Coming>
      )}
      <small className="cut">{link.url.replace("https://", "")}</small>
    </div>
  );
}
