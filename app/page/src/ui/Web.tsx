import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Browser, Leaf } from "../model/browser/browser";
import { CHROMIUM, daysOld, isOld } from "../model/browser/age";
import { withHint } from "../model/keys";
import { type Download, LARGEST } from "../model/browser/downloads";
import type { Tool } from "../model/browser/marks";
import type { Conversation } from "../model/conversation";
import type { Host } from "../model/host";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { sized } from "../model/words";
import type icons from "../design/ui.json";
import { MarkList, Marking, Picture, Tools, countOf } from "./Annotate";
import { useBelow } from "./below";
import { Again } from "./Coming";
import { afterPaint } from "./drawn";
import { Icon, Ui } from "./icons";
import { Tabs } from "./Tabs";
import { zoomAt } from "./zoom";
import { MenuItem, useMenuKeys } from "./RowMenu";
import { isSetOff } from "./slip";
import { SHOW_FILE } from "../model/system";

/** So long after something happened the place of the page can still move, as when the panel slides. */
const MOVES_FOR = 500;
/** What covers the page waits at most so long for a picture of it. A large page needs a while. */
const PICTURE_WITHIN = 2000;
/** So long after its place was given back the page is surely there. */
const BACK_WITHIN = 250;
/** Far from any window. A view that is hidden instead can't be drawn. */
const OUT_OF_SIGHT = -30_000;

/** The browser in the side panel. */
export function Web({ at, browser, host, isInView, isWide, flipWide }: {
  at: Conversation; browser: Browser; host: Host; isInView: boolean; isWide: boolean; flipWide: () => void;
}) {
  useStore(at);
  useStore(browser);
  const { shown, canMark } = browser;
  const tool = canMark ? browser.tool : null;
  const [hasMenu, setMenu] = useState(false);
  const [saysAge, setSaysAge] = useState(false);
  const dots = useRef<HTMLButtonElement>(null);
  const old = useRef<HTMLButtonElement>(null);
  const ages = useRef<HTMLDivElement>(null);
  useBelow(saysAge, () => old.current, ages);
  const { ways, isLoading, sized: narrow } = shown?.tab ?? { ways: { back: false, forward: false }, isLoading: false, sized: null };
  const { address = "" } = shown ?? {};
  useEffect(() => {
    setMenu(false);
    setSaysAge(false);
  }, [shown, isInView]);
  useEffect(() => void browser.recalls(), [browser, at.session]);
  useEffect(() => void (isInView && browser.nears()), [browser, isInView]);
  const { hasNewBrowser } = at;
  useEffect(() => {
    if (isInView && hasNewBrowser) at.sawBrowser();
  }, [at, isInView, hasNewBrowser]);
  const isAsleep = !!shown?.isAsleep && isInView;
  useEffect(() => {
    if (isAsleep) void browser.stirs(shown!);
  }, [browser, shown, isAsleep]);
  return (
    <div className="web">
      {browser.leaves.length > 0 && (
        <Tabs
          label="Pages" all="All tabs"
          tabs={browser.leaves.map((it) => ({
            id: String(it.id), name: it.name, icon: <SiteIcon of={it.tab?.icon ?? null} />, isOn: it === shown, pick: () => browser.pick(it), close: () => browser.close(it),
          }))}
        >
          <button type="button" className="ib sm" aria-label="New tab" title="New tab" onClick={() => browser.plus()}><Icon of="PLUS" /></button>
        </Tabs>
      )}
      <div className="wad">
        <button type="button" className="ib sm" aria-label="Back" title="Back" disabled={!ways.back} onClick={() => void browser.steps("back")}><Icon of="BACK" /></button>
        <button type="button" className="ib sm" aria-label="Forward" title="Forward" disabled={!ways.forward} onClick={() => void browser.steps("forward")}><Icon of="NEXT" /></button>
        <button type="button" className="ib sm" aria-label="Reload" title="Reload" disabled={!address} onClick={() => void browser.steps("reload")}>
          <Again name="Loading the page" isReading={isLoading} size={15} />
        </button>
        <Address key={shown?.id ?? ""} address={address} icon={!address ? "globe" : browser.sites.own(address) ? "server" : address.startsWith("https:") ? "lock-keyhole" : "globe"} go={(it) => void browser.goes(it)} />
        {isOld() && (
          <button ref={old} type="button" className="wold" aria-expanded={saysAge} title="The browser is old" onClick={() => setSaysAge(!saysAge)}>
            <Ui of="newer" size={14} />{daysOld()} days old
          </button>
        )}
        <button ref={dots} type="button" className={`ib sm ${hasMenu ? "on" : ""}`} aria-label="More" title="More" aria-expanded={hasMenu} disabled={!shown?.tab} onClick={() => setMenu(!hasMenu)}><Icon of="MORE" /></button>
      </div>
      <div className="wmid">
        <div className="wview">
          <Page at={at} browser={browser} leaf={shown} isInView={isInView} tool={tool} />
          {shown?.download && <Loads browser={browser} leaf={shown} of={shown.download} host={host} />}
          <Foot at={at} browser={browser} leaf={shown} tool={tool} />
        </div>
        {isWide && at.marks.length > 0 && <MarkList at={at} sent={() => { flipWide(); at.send(); }} />}
      </div>
      {saysAge && (
        <>
          <div className="veil" style={{ position: "fixed", inset: 0, zIndex: 4 }} onClick={() => setSaysAge(false)} />
          <div ref={ages} className="glass pop tr on wop" role="dialog" aria-label="The age of the browser">
            <b>This browser is {daysOld()} days old</b>
            <p>{`Chromium ${CHROMIUM.major}, from ${CHROMIUM.from.toLocaleDateString("en-US", { month: "short", day: "numeric" })}. Security holes found since then are still open in it. A new version of Servo brings a newer one.`}</p>
          </div>
        </>
      )}
      {hasMenu && shown?.tab && (
        <More button={() => dots.current} close={() => setMenu(false)} items={[
          ["phone", narrow ? "Full width" : "Phone width", () => void browser.flipPhone(shown)],
          ["external-link", "Open in your browser", () => host.openLink(address)],
          ["cookie", "Clear cookies and sign-ins", () => void browser.clears(shown)],
          ["settings", "Browser settings", () => host.openSettings(`browser/${at.root}`)],
        ]} />
      )}
    </div>
  );
}

/** Without what goes without saying. A page of another computer that isn't encrypted says so. */
export const short = (address: string, isOwn = /^http:\/\/(localhost|127\.0\.0\.1)[:/]/.test(address)) =>
  address.replace(isOwn ? "http://" : "https://", "").replace(/^([^/]+)\/$/, "$1");

function Address({ address, icon, go }: { address: string; icon: keyof typeof icons; go: (typed: string) => void }) {
  const [typed, setTyped] = useState<string | null>(null);
  const own = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!address) own.current?.focus({ preventScroll: true });
  }, []);
  return (
    <label className="well wurl">
      <Ui of={icon} size={14} color="var(--dim)" />
      <input
        ref={own} type="text" aria-label="Address" placeholder="Type an address" spellCheck={false} autoCapitalize="off" autoCorrect="off"
        value={typed ?? spelled(short(address))} onFocus={(it) => it.target.select()} onChange={(it) => setTyped(it.target.value)} onBlur={() => setTyped(null)}
        onKeyDown={(it) => {
          if (it.key === "Escape" && typed !== null) {
            it.stopPropagation();
            setTyped(null);
          }
          if (it.key !== "Enter" || it.nativeEvent.isComposing) return;
          go(typed ?? address);
          it.currentTarget.blur();
        }}
      />
    </label>
  );
}

function More({ items, close, button }: { button: () => Element | null; items: [keyof typeof icons, string, () => void][]; close: () => void }) {
  const keys = useMenuKeys<HTMLDivElement>(true);
  useBelow(true, button, keys.ref);
  return (
    <>
      <div className="veil" style={{ position: "fixed", inset: 0, zIndex: 4 }} onClick={close} />
      <div
        {...keys} className="glass pop tr on" role="menu" aria-label="More"
        style={{ position: "absolute", top: 0, left: 0, width: 236, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 5, outline: "none" }}
      >
        {items.map(([icon, name, does]) => <MenuItem key={name} icon={icon} name={name} pick={() => { close(); does(); }} />)}
      </div>
    </>
  );
}

/** The file that the page gives, over that row. */
function Loads({ browser, leaf, of, host }: { browser: Browser; leaf: Leaf; of: Download; host: Host }) {
  const { is, name, got, size, path, why, isOwners } = of;
  const said = is === "large" ? `Stopped, it is larger than ${sized(LARGEST)}`
    : is === "failed" ? spelled(why ?? "")
    : is === "asks" ? `${size ? `${sized(size)}. ` : ""}The page gives you this by itself`
    : is === "done" ? `${sized(size ?? got)}, ${isOwners ? "in your Downloads folder" : "downloaded"}`
    : howFar(got, size);
  return (
    <div className="wdl" role="group" aria-label="Download">
      {is === "large" || is === "failed" ? <span style={{ display: "flex", color: "var(--bad)" }}><Icon of="CROSS" /></span>
      : is === "done" ? <span style={{ display: "flex", color: "var(--ok)" }}><Icon of="CHECK" /></span>
      : <Ui of="download" size={15} color="var(--dim)" />}
      <b className="cut" title={spelled(name)}>{spelled(name)}</b>
      <span className={is === "loading" ? "num" : "num cut"} role={is === "loading" ? undefined : "status"}>{said}</span>
      {is === "loading" ? (
        <span className="wdb" role="progressbar" aria-label={`Downloading ${spelled(name)}`} {...(size ? { "aria-valuenow": Math.round((got / size) * 100) } : {})}>
          {size && <i style={{ width: `${Math.min(100, (got / size) * 100)}%` }} />}
        </span>
      ) : <span style={{ flex: 1 }} />}
      {is === "loading" && <button type="button" className="ch sml" onClick={() => browser.dropsDownload(leaf)}>Cancel</button>}
      {is === "asks" && <button type="button" className="ch sml" onClick={() => browser.dropsDownload(leaf)}>No</button>}
      {is === "asks" && <button type="button" className="ch sml" onClick={() => leaf.wantsFile?.(true)}>Download</button>}
      {is === "done" && path && !host.isAway && <button type="button" className="ch sml" onClick={() => host.reveal(path)}>{SHOW_FILE}</button>}
      {is !== "loading" && is !== "asks" && <button type="button" className="ib sm" aria-label="Close" title="Close" onClick={() => browser.dropsDownload(leaf)}><Icon of="X" /></button>}
    </div>
  );
}

/** `12 of 48 MB`, with one unit where both have the same. */
function howFar(got: number, size: number | null): string {
  if (!size) return sized(got);
  const [some, all] = [sized(got), sized(size)];
  const unit = all.slice(all.indexOf(" "));
  return `${some.endsWith(unit) ? some.slice(0, -unit.length) : some} of ${all}`;
}

/** The row under the page: sharing it, annotating it, and then what is said about it or what it is annotated with. */
function Foot({ at, browser, leaf, tool }: { at: Conversation; browser: Browser; leaf: Leaf | null; tool: Tool | null }) {
  const it = barOf(at, browser, leaf);
  const canMark = browser.canMark && (tool || !isDriven(at, leaf));
  if (!it && !canMark) return null;
  return (
    <div className={`wbar ${it?.isNeed && !tool ? "need" : ""}`}>
      {leaf && isUnseen(leaf) && <button type="button" className="ch sml wshare" onClick={() => browser.share(leaf)}>Share with Servo</button>}
      {canMark && (
        <button type="button" className={`ch sml wcm ${tool ? "on" : ""}`} aria-pressed={!!tool} title={withHint("Annotate the page", "annotate")} onClick={() => browser.marksWith(tool ? null : "element")}>
          <Ui of="mouse-pointer-2" size={15} />Annotate
        </button>
      )}
      {tool ? <Tools tool={tool} pick={(it) => browser.marksWith(it)} /> : it && (
        <>
          {it.icon === "spin" ? <Icon of="SPIN" /> : it.icon === "check" ? <span style={{ display: "flex", color: "var(--ok)" }}><Icon of="CHECK" /></span> : it.icon && <Ui of={it.icon} size={15} color="var(--need)" />}
          <span role="status" className={it.isShort ? "wsaid cut" : "wsaid"} title={it.isShort ? it.says : undefined}>{it.says}</span>
          {it.acts.map(([name, does]) => <button key={name} type="button" className="ch sml" onClick={does}>{name}</button>)}
        </>
      )}
    </div>
  );
}

/** Only the owner sees the tab. */
const isUnseen = (leaf: Leaf) => !!leaf.tab && !leaf.isShared && !leaf.wish;

/** Servo is at work on the page, so it changes under the pointer. */
const isDriven = (at: Conversation, leaf: Leaf | null) => at.isWorking && !!leaf?.isShared && !!leaf.tab?.did && leaf.tab.holder === "servo";

interface Said {
  icon?: keyof typeof icons | "spin" | "check";
  says: string;
  isNeed?: boolean;
  /** The buttons need the room more, so it is cut where there is too little. */
  isShort?: boolean;
  acts: [string, () => void][];
}

/** What is said about the page, and what can be done about it. The first that holds counts. */
function barOf(at: Conversation, browser: Browser, leaf: Leaf | null): Said | null {
  const { tab } = leaf ?? {};
  if (leaf?.wish) {
    return { icon: "hand", says: spelled(leaf.wish), isNeed: true, acts: [["No", () => browser.refuse(leaf)], ["Take over", () => browser.take(leaf)]] };
  }
  if (tab?.holder === "owner" && tab.stayed) {
    const says = `The page wanted to go to ${spelled(tab.stayed)} by itself, and stayed`;
    return { icon: "hand", says, isNeed: true, isShort: true, acts: isUnseen(leaf!) ? [] : [["Give back", () => browser.giveBack(leaf!)]] };
  }
  if (leaf && isUnseen(leaf)) return { says: "Only you see this tab", isShort: true, acts: [] };
  if (leaf && tab?.holder === "owner") {
    return { icon: "hand", says: "You have it. Servo waits, and doesn’t see the page", isNeed: true, acts: [["Give back", () => browser.giveBack(leaf)]] };
  }
  if (tab?.asksOwner) return { icon: "clock", says: "Servo waits for your answer", acts: [] };
  if (leaf?.blocked.length) return { says: `This page may not load from ${spelled(leaf.blocked[0]!)}, and could send there what it shows`, acts: [["Allow", () => void browser.lets(leaf)]] };
  const { isDone } = browser.marks;
  const sent = browser.marks.sentOn(null);
  if (isDone && sent.length && !at.isWorking) return { icon: "check", says: `${countOf(sent.length)} done`, acts: [["Clear", () => browser.marks.clear(sent)]] };
  if (sent.length && at.isWorking && !tab?.did) return { icon: "spin", says: `Servo works on ${countOf(sent.length)}`, acts: [] };
  if (leaf && tab?.did) {
    return { ...(at.isWorking ? { icon: "spin" as const } : {}), says: `Servo ${spelled(tab.did).replace(/^\w/, (it) => it.toLowerCase()).replace(/"([^"]*)"/g, "“$1”")}`, acts: [["Take over", () => browser.take(leaf)]] };
  }
  return null;
}

/**
 * The place of the page. Its view lies over the app, so while something else is to be seen there a picture of
 * the page is here and the page itself is drawn where nobody sees it. One of the two is always on the screen:
 * the page goes only once its picture was painted, and the picture only once the page is back. The view is not
 * hidden for that, because one that is shown again has nothing in it until it is drawn.
 */
function Page({ at, browser, leaf, isInView, tool }: { at: Conversation; browser: Browser; leaf: Leaf | null; isInView: boolean; tool: Tool | null }) {
  const own = useRef<HTMLDivElement>(null);
  const [picture, setPicture] = useState<ImageBitmap | null>(null);
  const hasPage = !!leaf?.view && !!leaf.address && !leaf.hasCrashed && !leaf.problem;
  const view = leaf?.view ?? null;
  // What is marked on, for a moment longer than the owner marks something.
  const [marked, setMarked] = useState<{ leaf: Leaf; tool: Tool } | null>(null);
  const [isDrawn, setDrawn] = useState(false);
  const marks = !hasPage || !isInView ? null : tool ?? (marked?.leaf === leaf ? marked!.tool : null);
  useEffect(() => {
    if (tool && leaf) return setMarked({ leaf, tool });
    const timer = window.setTimeout(() => setMarked(null), BACK_WITHIN);
    return () => window.clearTimeout(timer);
  }, [leaf, tool]);
  useEffect(() => setDrawn(false), [tool === null, leaf, view]);
  const goes = !!tool && isDrawn;
  const wants = useRef({ goes, isInView, hasPage });
  wants.current = { goes, isInView, hasPage };
  const looks = useRef<() => void>(() => {});

  useLayoutEffect(() => {
    if (!leaf || !view) return;
    const div = own.current!;
    let last = "";
    let is: "here" | "leaving" | "away" = "here";
    let turn = 0;
    let timer = 0;
    const leaves = (tab: NonNullable<Leaf["tab"]>) => {
      const mine = (turn += 1);
      const away = () => {
        if (mine !== turn || is !== "leaving") return;
        window.clearTimeout(timer);
        is = "away";
        look();
      };
      is = "leaving";
      window.clearTimeout(timer);
      timer = window.setTimeout(away, PICTURE_WITHIN);
      void tab.picture().then(createImageBitmap).then((it) => {
        if (mine !== turn) return it.close();
        setPicture(it);
        afterPaint(away);
      }, away);
    };
    const comes = () => {
      is = "here";
      const mine = (turn += 1);
      window.clearTimeout(timer);
      timer = window.setTimeout(() => mine === turn && setPicture(null), BACK_WITHIN);
    };
    const look = () => {
      // The page would be a frame ahead of the panel. `stirs` looks again in the next one.
      if (isSetOff) return;
      const { goes, isInView, hasPage } = wants.current;
      const { left: x, top: y, width, height } = div.getBoundingClientRect();
      const isCovered = !goes && isInView && hasPage && isUnder(div, x, y, width, height);
      if (isCovered && is === "here" && leaf.tab) leaves(leaf.tab);
      if (!isCovered && is !== "here") comes();
      const zoom = zoomAt(div);
      const place = {
        x: goes || is === "away" ? OUT_OF_SIGHT : x * zoom, y: y * zoom, width: width * zoom, height: height * zoom,
        is_shown: isInView && hasPage && width > 0 && height > 0,
      };
      const now = JSON.stringify(place);
      if (now !== last) browser.place(leaf, place);
      last = now;
    };
    let until = 0;
    let frame = 0;
    const follows = () => {
      look();
      frame = performance.now() < until ? requestAnimationFrame(follows) : 0;
    };
    const stirs = () => {
      until = performance.now() + MOVES_FOR;
      if (!frame) frame = requestAnimationFrame(follows);
    };
    look();
    stirs();
    looks.current = () => {
      look();
      stirs();
    };
    const sizes = new ResizeObserver(stirs);
    sizes.observe(div);
    // What opens over it, such as a menu or a dialog, is added to the page or changes a class.
    const changes = new MutationObserver(stirs);
    changes.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["class", "open", "style"] });
    window.addEventListener("resize", stirs);
    return () => {
      turn += 1;
      looks.current = () => {};
      window.clearTimeout(timer);
      cancelAnimationFrame(frame);
      sizes.disconnect();
      changes.disconnect();
      window.removeEventListener("resize", stirs);
      browser.place(leaf, { x: 0, y: 0, width: 800, height: 600, is_shown: false });
      setPicture(null);
    };
  }, [browser, leaf, view]);
  useLayoutEffect(() => looks.current(), [hasPage, isInView, goes]);

  return (
    <div ref={own} className="scroll wscr">
      {marks ? <Marking key={leaf!.id} at={at} page={leaf!.tab!} tool={marks} isReady={() => afterPaint(() => setDrawn(true))} />
      : hasPage ? picture && <Picture of={picture} />
      : leaf?.hasCrashed ? <Says text="This page crashed" act="Load it again" press={() => void browser.steps("reload")} />
      : leaf?.problem ? <Says text={spelled(leaf.problem)} {...(leaf.address ? { act: "Try again", press: () => void browser.goes(leaf.address) } : {})} />
      : leaf?.isAsleep ? null
      : leaf?.was ? <Says text={`${spelled(leaf.was)} was closed when Servo started again`} act="Open it again" press={() => void browser.steps("reload")} />
      : <Start browser={browser} />}
    </div>
  );
}

/** Whether something else is in front of any of five spots in it. */
function isUnder(div: HTMLElement, x: number, y: number, width: number, height: number): boolean {
  const spots = [[0.5, 0.5], [0.04, 0.04], [0.96, 0.04], [0.04, 0.96], [0.96, 0.96]] as const;
  return spots.some(([right, down]) => {
    const top = document.elementFromPoint(x + width * right, y + height * down);
    return !!top && !div.contains(top);
  });
}

const Says = ({ text, act, press }: { text: string; act?: string; press?: () => void }) => (
  <div className="wsays">
    <p>{text}</p>
    {act && <button type="button" className="ch sml" onClick={press}>{act}</button>}
  </div>
);

/** The icon that a site gives itself, or a globe. */
export function SiteIcon({ of, size = 14 }: { of: Blob | null; size?: number }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    const made = of && URL.createObjectURL(of);
    setUrl(made);
    return () => {
      if (made) URL.revokeObjectURL(made);
    };
  }, [of]);
  return url ? <img className="wfav" src={url} alt="" onError={() => setUrl(null)} style={{ width: size, height: size }} /> : <Ui of="globe" size={size === 14 ? 13 : size} {...(size === 14 ? { color: "var(--dim)" } : {})} />;
}

/** What there is to open. */
function Start({ browser }: { browser: Browser }) {
  const { ports, known } = browser.sites;
  const lists: [string, { icon: keyof typeof icons; name: string; note: string }[]][] = [
    ["Running in this session", ports.map((it) => ({ icon: "server", name: `localhost:${it.port}`, note: spelled(it.job) }))],
    ["Allowed in this project", known.map((it) => ({ icon: "globe", name: it, note: "" }))],
  ];
  return (
    <div className="wnew">
      {lists.map(([head, rows]) => rows.length > 0 && (
        <div key={head}>
          <h3 className="mh">{head}</h3>
          {rows.map(({ icon, name, note }) => (
            <button key={name} type="button" className="lrow" onClick={() => void browser.goes(name)}>
              <Ui of={icon} size={16} color={icon === "server" ? "var(--c7)" : "var(--dim)"} />
              <span className="lnm">{name}</span><span className="cut lds">{note}</span>
            </button>
          ))}
        </div>
      ))}
    </div>
  );
}
