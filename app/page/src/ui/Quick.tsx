import { type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Host } from "../model/host";
import { type Looks, rootOf } from "../model/look";
import { type Known, type Offer, type PanelHost, type QuickRow, type Refusal, type Shows, type Target, type Told, WAITS } from "../model/quick";
import { drawnKey } from "../model/shortcut";
import { useStore } from "../model/store";
import { spelled } from "../model/seen";
import { ago, opener, sentence } from "../model/words";
import { useLight } from "./light";
import { afterPaint } from "./drawn";
import { Icon, PlainSpaces, SpaceIcon, Ui } from "./icons";
import { AskForKey } from "./KeyRecorder";
import { MARKS } from "./Sidebar";

/** How long the panel takes to go away, as in `quick.css`, in milliseconds. */
const GOES = 130;
/** The rounding of its corners, which the glass under it has too. */
const CORNERS: Record<Shows, number> = { quick: 26, menu: 18 };

/** The panel over other apps. Its page is there all the time, and shows nothing until the panel opens. */
export function QuickPanel({ panel, host, looks }: { panel: PanelHost; host: Host; looks: Looks }) {
  const look = useStore(looks).now;
  const root = rootOf({ ...look, solid: 100 }, useLight());
  const [known, setKnown] = useState<Known>({ needs: [], works: [], fresh: [] });
  const [offer, setOffer] = useState<Offer | null>(null);
  const [shows, setShows] = useState<Shows | null>(null);
  const [isShut, setShut] = useState(true);
  const [opened, setOpened] = useState(0);
  const said = useRef<(it: Told) => void>(() => {});
  const card = useRef<HTMLDivElement>(null);
  const going = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const close = useRef(() => {});
  close.current = () => {
    if (isShut) return;
    panel.ground(null);
    setShut(true);
    going.current = setTimeout(() => {
      setShows(null);
      panel.hide();
    }, GOES);
  };
  const isOpen = useRef(false);
  isOpen.current = !isShut;

  useEffect(() => {
    panel.told((it) => {
      const told = it as Told;
      if (told.is === "known") setKnown(told.known);
      else if (told.is === "offers") setOffer(told.offer);
      else if (told.is === "sent" || told.is === "refused") said.current(told);
    });
    panel.tell({ is: "asks" });
    void panel.opens((what) => {
      if (!what) return close.current();
      clearTimeout(going.current);
      setShows(what);
      setShut(false);
      setOpened((it) => it + 1);
    }).then(() => panel.hide());
    // The owner went on elsewhere.
    const leaves = () => close.current();
    window.addEventListener("blur", leaves);
    // The app's menu takes these keys.
    host.picks((name) => {
      if (name === "undo" || name === "redo") document.execCommand(name);
    });
    return () => window.removeEventListener("blur", leaves);
  }, []);

  useLayoutEffect(() => {
    const it = card.current;
    if (isShut || !shows || !it) return;
    const lies = () => {
      if (isOpen.current) panel.ground({ x: it.offsetLeft, y: it.offsetTop, width: it.offsetWidth, height: it.offsetHeight, corner: CORNERS[shows] });
    };
    let isPainted = false;
    const watch = new ResizeObserver(() => isPainted && lies());
    watch.observe(it);
    // Glass with nothing on it would show for a moment.
    afterPaint(() => {
      isPainted = true;
      lies();
    });
    return () => watch.disconnect();
  }, [isShut, shows, opened]);

  const leave = () => close.current();
  return (
    <PlainSpaces.Provider value={look.icons === false}>
      <div className={`${root.className} ${look.glass ? "clear" : ""}`} style={root.style as React.CSSProperties}>
        <div className={`outer ${isShut ? "shut" : ""}`} inert={isShut} onPointerDown={(event) => event.target === event.currentTarget && leave()}>
          {shows === "menu" && <BarMenu ref={card} key={opened} known={known} panel={panel} host={host} shortcut={look.quick} close={leave} />}
          {/* What was typed stays, also while the window is closed. */}
          <QuickWindow ref={card} isShown={shows === "quick"} opened={opened} said={said} known={known} offer={offer} setOffer={setOffer} panel={panel} hasKey={!!look.quick} close={leave} />
        </div>
      </div>
    </PlainSpaces.Provider>
  );
}

type Of = React.RefObject<HTMLDivElement | null>;

function QuickWindow({ ref, isShown, opened, said, known, offer, setOffer, panel, hasKey, close }: {
  ref: Of; isShown: boolean; opened: number; said: React.RefObject<(it: Told) => void>; known: Known; panel: PanelHost; hasKey: boolean; close: () => void;
  /** What was brought from another app. */
  offer: Offer | null; setOffer: (it: Offer | null) => void;
}) {
  const [text, setText] = useState("");
  const [picked, setPicked] = useState<Target | null>(null);
  const [isListed, setListed] = useState(false);
  const [why, setWhy] = useState<Refusal | null>(null);
  const [isSending, setSending] = useState(false);
  const count = useRef(0);
  const field = useRef<HTMLTextAreaElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [greeting, setGreeting] = useState("");
  // One that has ended or a workspace that was taken away is still where the owner wanted it to go, as long as there is text.
  const to = picked ?? offer?.to ?? known.fresh[0] ?? null;
  const quote = offer?.quote;
  const isNew = !!offer?.asksFor && to === offer.to;
  /** The one that it opened with last. */
  const last = useRef<Offer | null>(null);
  /** The one that went with the last message, and where that went. */
  const sent = useRef<{ offer: Offer | null; to: Target } | null>(null);

  useLayoutEffect(() => {
    if (!isShown) return;
    const now = new Date();
    setGreeting(opener(now.getHours(), now.getDay() % 6 === 0, now.getMinutes()));
    setListed(false);
    if (!text || offer !== last.current) setPicked(null);
    // Like the text, it stays only with something typed about it.
    if (!text && offer === last.current) setOffer(null);
    if (offer !== last.current) changes();
    last.current = offer;
    field.current?.focus();
    field.current?.select();
  }, [isShown, opened]);
  useLayoutEffect(() => {
    if (!isListed) return;
    const it = list.current?.querySelector<HTMLElement>("[aria-pressed=true]") ?? list.current?.querySelector<HTMLElement>(".opt");
    // It can't have the keyboard while it is still hidden.
    if (it) requestAnimationFrame(() => it.focus());
  }, [isListed]);

  said.current = (it) => {
    if (it.is === "known" || it.is === "offers" || it.n !== count.current) return;
    setSending(false);
    const went = sent.current?.offer ?? null;
    if (it.is === "refused") {
      // What it was about comes back with it, also when something else was brought meanwhile.
      last.current = went;
      setOffer(went);
      setPicked(sent.current!.to);
      return setWhy(it.why);
    }
    setText("");
    setPicked(null);
    if (offer !== went) return;
    setOffer(null);
    close();
  };
  const changes = () => {
    if (why) panel.tell({ is: "drops" });
    setWhy(null);
  };
  const send = (opens: boolean) => {
    if (!to || !text.trim() || isSending) return;
    setWhy(null);
    setListed(false);
    setSending(true);
    sent.current = { offer, to };
    panel.tell({ is: "send", n: (count.current += 1), text: text.trim(), to, opens, ...(quote ? { quote } : {}) });
  };
  const pick = (it: Target) => {
    changes();
    setPicked(it);
    if (known.needs.some((one) => one.session === it.session)) setWhy(WAITS);
    setListed(false);
    field.current?.focus();
  };
  const toWindow = () => {
    panel.tell({ is: "open", session: to?.session ?? null, n: count.current });
    if (why?.goes) {
      setText("");
      setOffer(null);
    }
    setWhy(null);
    close();
  };
  const keys = (event: KeyboardEvent) => {
    if (event.nativeEvent.isComposing) return;
    const inField = event.target === field.current;
    if (event.key === "Escape") {
      event.preventDefault();
      if (!isListed) return close();
      setListed(false);
      field.current?.focus();
    } else if (event.key === "Enter" && !event.shiftKey && inField) {
      event.preventDefault();
      send(event.metaKey);
    } else if (event.key === "ArrowDown" && inField && !text.includes("\n")) {
      event.preventDefault();
      setListed(true);
    } else if (isListed && !inField) walk(event, list.current);
  };
  const row = (it: Target, state?: QuickRow["state"], note?: string) => {
    const isOn = to?.session === it.session && to.root === it.root;
    return (
      <button key={it.session ?? it.root} type="button" className="opt" aria-pressed={isOn} onClick={() => pick(it)}>
        <SpaceIcon icon={it.icon} color={it.color} />
        <span className="cut">{it.name}</span>
        <span className="cut" style={{ flex: 1, fontSize: 12, color: "var(--dim)" }}>{note}</span>
        {isOn && <Icon of="TICK" />}
        <span className="st" title={state && MARKS[state][1]}>{state && MARKS[state][0]}</span>
      </button>
    );
  };
  const there = [...known.needs, ...known.works];
  const hint = !to ? "Open a folder in Servo first" : quote ? "What should Servo do with it?" : to.session ? "Message this session" : to === offer?.to ? "What should Servo do here?" : greeting;
  const fresh = offer?.to && !known.fresh.some((it) => it.root === offer.to!.root) ? [offer.to, ...known.fresh] : known.fresh;
  return (
    <div ref={isShown ? ref : null} className="quick" role="dialog" aria-label="Quick window" hidden={!isShown} onKeyDown={keys}>
      {quote && (
        <div className="qtq">
          <Ui of="clipboard-paste" color="var(--dim)" />
          <span className="cut" title={quote.text.slice(0, 2000)}>{spelled(quote.text.slice(0, 300).replace(/\s+/g, " ").trim())}</span>
          <small>{quote.from ? `Text from ${spelled(quote.from)}` : "Text from another app"}</small>
          <button type="button" className="ib sm" aria-label="Remove the text" title="Remove" onClick={() => { changes(); setOffer(null); field.current?.focus(); }}><Icon of="X" /></button>
        </div>
      )}
      <div className="qhead">
        <textarea
          ref={field} rows={1} aria-label="Message" placeholder={hint} value={text} readOnly={isSending} spellCheck
          onChange={(event) => {
            changes();
            setText(event.target.value);
          }}
        />
        <button type="button" className={`send ${text.trim() ? "" : "quiet"} ${isSending ? "busy" : ""}`} aria-label="Send" disabled={isSending} onClick={(event) => send(event.metaKey)}>
          <span className="i1"><Icon of="UP" /></span>
        </button>
      </div>
      <div className="qto">
        {to ? (
          <button type="button" className="tx" aria-expanded={isListed} onClick={() => setListed(!isListed)}>
            <span style={{ color: "var(--dim)" }}>{to.session ? "To" : "New session in"}</span>
            <span style={{ display: "flex", margin: "0 1px 0 3px" }}><SpaceIcon icon={to.icon} color={to.color} size={15} /></span>
            <span className="cut">{to.name}</span><Icon of="DOWN" />
          </button>
        ) : <button type="button" className="tx" onClick={toWindow}>Open Servo</button>}
        <span style={{ flex: 1 }} />
        <span className="qkeys"><span className="kbd">⌘↩</span>&nbsp; also opens it</span>
      </div>
      {isNew && !why && (
        <div className="say">
          <span style={{ flex: 1, minWidth: 0 }}>
            <span className="cut" style={{ display: "block", fontWeight: 600 }}>{spelled(offer.asksFor!)} is new to Servo</span>
            <span style={{ color: "var(--dim)" }}>Servo asks whether you trust it before it reads anything there.</span>
          </span>
        </div>
      )}
      {why && (
        <div className="say" role="alert">
          <Ui of="triangle-alert" size={15} color="var(--need)" /><span style={{ flex: 1 }}>{sentence(why.text)}</span>
          <button type="button" className="ch lt" onClick={toWindow}>{why.act}</button>
        </div>
      )}
      <div className={`grow ${isListed ? "on" : ""}`}>
        <div>
          <div ref={list} className="qlist">
            {there.length > 0 && <h2>A session that is there</h2>}
            {there.map((it) => row(it, it.state, it.line ?? ""))}
            <h2>A new session in</h2>
            {fresh.map((it) => row(it))}
          </div>
        </div>
      </div>
      {!hasKey && <AskForKey panel={panel} taken={() => field.current?.focus()} />}
    </div>
  );
}

function BarMenu({ ref, known, panel, host, shortcut, close }: {
  ref: Of; known: Known; panel: PanelHost; host: Host; shortcut?: string | undefined; close: () => void;
}) {
  useEffect(() => ref.current?.focus(), []);
  const then = (act: () => void) => () => {
    close();
    act();
  };
  const row = (it: QuickRow) => (
    <button key={it.session} type="button" className="opt two" role="menuitem" onClick={then(() => panel.tell({ is: "open", session: it.session }))}>
      <SpaceIcon icon={it.icon} color={it.color} />
      <span style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
        <span className="cut" style={it.line ? { lineHeight: "18px" } : undefined}>{it.name}</span>
        {it.line && <span className="cut" style={{ fontSize: 12, lineHeight: "16px", color: "var(--need)" }}>{it.line}</span>}
      </span>
      <span style={{ fontSize: 12, color: "var(--dim)", fontVariantNumeric: "tabular-nums" }}>{ago(it.since)}</span>
      <span className="st" title={MARKS[it.state][1]}>{MARKS[it.state][0]}</span>
    </button>
  );
  const item = (name: string, icon: "plus" | "app-window" | "external-link" | "settings" | "log-out", keys: string, act: () => void) => (
    <button type="button" className="opt" role="menuitem" onClick={act}>
      <Ui of={icon} stroke={1.4} /><span style={{ flex: 1 }}>{name}</span><span style={{ color: "var(--dim)" }}>{keys}</span>
    </button>
  );
  return (
    <div
      ref={ref} className="bmenu" role="menu" aria-label="Servo" tabIndex={-1} style={{ outline: "none" }}
      onKeyDown={(event) => (event.key === "Escape" ? close() : walk(event, ref.current))}
    >
      {known.needs.length > 0 && <><h2>Needs you</h2>{known.needs.map(row)}<hr /></>}
      {known.works.length > 0 && <><h2>Working</h2>{known.works.map(row)}<hr /></>}
      {item("New session", "plus", "⌘N", then(() => panel.tell({ is: "new" })))}
      {item("Quick window", "app-window", shortcut ? drawnKey(shortcut) : "Set a shortcut…", () => panel.open())}
      {item("Open Servo", "external-link", "", then(() => panel.tell({ is: "open" })))}
      {item("Settings…", "settings", "⌘,", then(() => host.openSettings()))}
      {item("Quit Servo", "log-out", "⌘Q", then(() => panel.tell({ is: "quits" })))}
    </div>
  );
}

/** Go through the rows of `list` with the arrow keys, around its ends. */
function walk(event: KeyboardEvent, list: HTMLElement | null) {
  const by = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (!by || !list) return;
  event.preventDefault();
  const rows = [...list.querySelectorAll<HTMLElement>(".opt")];
  const at = rows.indexOf(document.activeElement as HTMLElement);
  rows[at < 0 ? (by > 0 ? 0 : rows.length - 1) : (at + by + rows.length) % rows.length]?.focus();
}
