import type * as Servo from "servo-protocol";
import { useEffect, useRef, useState } from "react";
import { frameAt } from "../host/view-at";
import type { Canvases, Failed, Leaf, Wanted } from "../model/canvases";
import type { Tool } from "../model/browser/marks";
import type { Conversation } from "../model/conversation";
import type { Host } from "../model/host";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { MarkList, Marking, Tools, countOf } from "./Annotate";
import { useBelow } from "./below";
import { Bar, Coming } from "./Coming";
import { Dialog } from "./Dialog";
import { IconPicker } from "./IconPicker";
import { Icon, ListedIcon, PlainSpaces, Ui, isSpaceIcon } from "./icons";
import { useLight } from "./light";
import { useCopy } from "./Parts";

/** Its own icon, from the list that projects have theirs from, or the one of its kind. */
const iconOf = ({ icon, kind }: Partial<Servo.CanvasFacts>) => (icon && isSpaceIcon(icon) ? icon : kind === "plugin" ? "puzzle" : "panels-top-left");
export const CanvasIcon = ({ of, size = 15 }: { of: Partial<Servo.CanvasFacts>; size?: number }) => <ListedIcon of={iconOf(of)} size={size} />;

/** The pages of all open canvases, each in a frame that reaches nothing. They go on while another tab is in front. */
export function CanvasPages({ at, host, front, isWide, flipWide }: { at: Conversation; host: Host; front: string | null; isWide: boolean; flipWide: () => void }) {
  useStore(at);
  const canvases = useStore(at.canvases);
  const theme = useLight() ? "light" : "dark";
  useEffect(() => {
    canvases.comes();
    return () => canvases.hides();
  }, [canvases]);
  useEffect(() => canvases.themed(theme), [canvases, theme]);
  const now = front === null ? null : canvases.of(front);
  const version = now?.version;
  useEffect(() => {
    if (front !== null) canvases.sees(front);
  }, [canvases, front, version]);
  // What is not in front any more is not marked on.
  useEffect(() => () => canvases.marksWith(null), [canvases, front]);
  if (!host.frame) return null;
  const tool = now && canvases.toolOn(now.name);
  const page = now && canvases.markable(now.name);
  const hasList = isWide && !!now && at.marks.length > 0;
  return (
    <>
      <div className={`cv ${now ? "on" : ""} ${hasList ? "list" : ""}`} inert={!now}>
        {canvases.open.flatMap((it) => canvases.leavesOf(it.name).map((leaf) => (
          <Frame key={leaf.id} leaf={leaf} host={host} name={canvases.titleOf(it)} theme={theme} isShown={it === now && leaf.isDrawn} />
        )))}
        {now && !canvases.leavesOf(now.name).some((it) => it.isDrawn) && (
          <Coming label="Opening the canvas" className="cvc"><Bar w="46%" h={20} /><Bar w="30%" /><Bar w="100%" h={120} r={12} /><Bar w="88%" /><Bar w="94%" /><Bar w="70%" /></Coming>
        )}
        {tool && page && <Marking key={`marks ${page.id}`} at={at} page={page} tool={tool} />}
        {hasList && <MarkList at={at} sent={() => { flipWide(); at.send(); }} />}
      </div>
      {now && <Strip key={now.name} at={at} canvases={canvases} it={now} tool={tool} />}
      {canvases.link !== null && <LinkDialog who="A canvas" address={canvases.link} close={() => canvases.answered()} open={() => { const { link } = canvases; canvases.answered(); host.openLink(link!); }} />}
    </>
  );
}

function Frame({ leaf, host, name, theme, isShown }: { leaf: Leaf; host: Host; name: string; theme: string; isShown: boolean }) {
  const live = leaf.page.address;
  const isAway = !!live && !host.live;
  useEffect(() => void (isAway && leaf.isAway()), [leaf, isAway]);
  if (isAway) return isShown && <p className="cvc" style={{ margin: 0, color: "var(--dim)" }}>This canvas can be shown only on the computer that Servo runs on.</p>;
  // What is in the frame of a live page has the sandbox of this one too, and needs an origin of its own.
  return (
    <iframe
      title={name} src={live ? host.live!(Number(new URL(live).port)) : frameAt(host.frame!, leaf.page.sites)} sandbox={live ? "allow-scripts allow-same-origin allow-forms" : "allow-scripts"} allow="" referrerPolicy="no-referrer" tabIndex={isShown ? 0 : -1}
      style={{ colorScheme: theme, visibility: isShown ? "visible" : "hidden" }} onLoad={(event) => leaf.takes(event.currentTarget, theme)}
    />
  );
}

/** What is to be said of the page that is in front. It only counts until the owner wants to see it. */
function Strip({ at, canvases, it, tool }: { at: Conversation; canvases: Canvases; it: Servo.CanvasFacts; tool: Tool | null }) {
  const [open, setOpen] = useState<"errors" | "sites" | null>(null);
  const [opened, setOpened] = useState<number | null>(null);
  const all = canvases.errorsOf(it.name);
  const wanted = canvases.wantsOf(it.name);
  useEffect(() => setOpened(null), [it.version]);
  // Once the last one is allowed there is nothing more to look at.
  useEffect(() => {
    if (!wanted.length) setOpen((was) => (was === "sites" ? null : was));
  }, [wanted.length]);
  const canMark = !!canvases.markable(it.name);
  const pick = (one: Tool | null) => {
    setOpen(null);
    canvases.marksWith(it.name, one);
  };
  const sent = at.pageMarks.sentOn(it.name);
  const isDone = at.pageMarks.isDone && !at.isWorking;
  const has = all.length > 0 || wanted.length > 0;
  return (
    <div className="cve">
      {open === "sites" && wanted.length > 0 && <Sites canvases={canvases} name={it.name} wanted={wanted} close={() => setOpen(null)} />}
      {open === "errors" && all.length > 0 && (
        <div className="scroll cvn">
          {all.map((one, n) => <Row key={n} it={one} isOpen={opened === n} press={() => setOpened(opened === n ? null : n)} />)}
        </div>
      )}
      <div className="cvb wbar">
        <button
          type="button" className={`ch sml wcm ${tool ? "on" : ""}`} aria-pressed={!!tool} disabled={!canMark}
          title="Annotate the page  ⇧⌘M" onClick={() => pick(tool ? null : "element")}
        >
          <Ui of="mouse-pointer-2" size={15} />Annotate
        </button>
        {tool && <Tools tool={tool} pick={pick} />}
        {!tool && !has && sent.length > 0 && (isDone || at.isWorking) && (
          <>
            {isDone ? <span style={{ display: "flex", color: "var(--ok)" }}><Icon of="CHECK" /></span> : <Icon of="SPIN" />}
            <span role="status" className="cut">{isDone ? `${countOf(sent.length)} done` : `Servo works on ${countOf(sent.length)}`}</span>
            {isDone && <button type="button" className="ch sml" onClick={() => at.pageMarks.clear(sent)}>Clear</button>}
          </>
        )}
        {!tool && all.length > 0 && (
          <button type="button" className="tx" aria-expanded={open === "errors"} onClick={() => setOpen(open === "errors" ? null : "errors")}>
            <Ui of="triangle-alert" size={15} color="var(--bad)" />{all.length === 1 ? "1 error" : `${all.length} errors`}<span className={`cvd ${open === "errors" ? "up" : ""}`}><Icon of="DOWN" /></span>
          </button>
        )}
        {!tool && wanted.length > 0 && (
          <button type="button" className="tx" aria-expanded={open === "sites"} onClick={() => setOpen(open === "sites" ? null : "sites")}>
            <Ui of="globe" size={15} color="var(--need)" /><span><span className="cvlong">Wants to load from </span>{wanted.length === 1 ? "1 site" : `${wanted.length} sites`}</span><span className={`cvd ${open === "sites" ? "up" : ""}`}><Icon of="DOWN" /></span>
          </button>
        )}
        {!tool && <span style={{ flex: 1 }} />}
        {!tool && all.length > 0 && it.kind !== "plugin" && <button type="button" className="ch sml" onClick={() => at.puts(`Fix ${all.length === 1 ? "the error" : "the errors"} on the canvas "${it.name}".`)}>Ask to fix</button>}
      </div>
    </div>
  );
}

const KINDS: Record<Wanted["kinds"][number], string> = { script: "A script", style: "A style sheet", font: "A font", picture: "A picture", media: "A video or sound", data: "Data" };

/** The sites that the page was kept from. Each is allowed by itself, for this page alone. */
function Sites({ canvases, name, wanted, close }: { canvases: Canvases; name: string; wanted: Wanted[]; close: () => void }) {
  return (
    <section className="cvs" aria-label="Sites this page wants to load from">
      <h3>Sites this page wants to load from</h3><p>It can also send them whatever is on it.</p>
      <button type="button" className="ib xs" aria-label="Close" onClick={close}><Icon of="X" /></button>
      <div className="scroll">
        {wanted.map(({ site, kinds, isAllowed }) => (
          <div key={site} className="cvo">
            <Ui of="globe" size={15} color="var(--dim)" /><b className="cut" title={site}>{site}</b><span className="cut">{kinds.map((it, n) => (n ? KINDS[it].toLowerCase() : KINDS[it])).join(", ")}</span>
            <button type="button" className="ch sml" disabled={isAllowed} aria-label={`Allow ${site}`} onClick={() => canvases.allows(name, site)}>{isAllowed ? "Allowed" : "Allow"}</button>
          </div>
        ))}
      </div>
    </section>
  );
}

function Row({ it, isOpen, press }: { it: Failed; isOpen: boolean; press: () => void }) {
  const [isCopied, copy] = useCopy(() => `${it.title}\n${it.more}`.trim());
  return (
    <div>
      <button type="button" className="row cvr" aria-expanded={isOpen} title={spelled(it.title)} onClick={press}>
        <span className={`cvd ${isOpen ? "" : "shut"}`}><Icon of="DOWN" /></span><span className={isOpen ? "cvw" : "cut"}>{spelled(it.title)}</span>
        {it.count > 1 && <span className="num">{it.count} times</span>}
      </button>
      {isOpen && (
        <div className="paper cvm">
          <pre>{spelled(it.more || it.title)}</pre>
          <button type="button" className="ib sm" aria-label={isCopied ? "Copied" : "Copy"} title="Copy" onClick={copy}><Icon of={isCopied ? "CHECK" : "COPY"} /></button>
        </div>
      )}
    </div>
  );
}

/** A page can press its own links, and an address can carry something away, so all of it is shown first. */
export function LinkDialog({ who, address, close, open }: { who: string; address: string; close: () => void; open: () => void }) {
  return (
    <Dialog title="Open this link?" width={460} close={close}>
      <p className="wgp">{who} wants to open it in your browser. The address can hold what the page knows.</p>
      <div className="paper cva">{spelled(address)}</div>
      <div className="sbtns">
        <button type="button" className="ch lt" data-first="" onClick={close}>Cancel</button>
        <button type="button" className="ch go" onClick={open}>Open</button>
      </div>
    </Dialog>
  );
}

/** The icon on the tab of a canvas, which can be changed with a click on it once that tab is in front. */
export const CanvasTabIcon = ({ of, change }: { of: Servo.CanvasFacts; change: (() => void) | null }) =>
  change ? <span className="cvt" title="Change the icon" onClick={(event) => { event.stopPropagation(); change(); }}><CanvasIcon of={of} size={14} /></span> : <CanvasIcon of={of} size={14} />;

/** The icons under the tab of a canvas, which are those that a project can have. */
export function CanvasIcons({ canvases, name, tab, close }: { canvases: Canvases; name: string; tab: () => Element | null | undefined; close: () => void }) {
  const own = useRef<HTMLDivElement>(null);
  const it = canvases.of(name);
  useBelow(!!it, tab, own, "left");
  // It can be closed by the model meanwhile.
  useEffect(() => {
    if (!it) close();
  }, [it]);
  if (!it) return null;
  const pick = (icon: string | null) => {
    close();
    canvases.setIcon(name, icon);
  };
  return (
    <>
      <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed", zIndex: 4 }} onClick={close} />
      <div ref={own} className="glass pop tl2 on cvp" role="dialog" aria-label={`Icon of ${canvases.titleOf(it)}`}>
        {/* A setting turns the icons of projects off, and not these. */}
        <PlainSpaces.Provider value={false}><IconPicker icon={iconOf(it)} color="gray" pick={pick} /></PlainSpaces.Provider>
        {it.has_own_icon && <button type="button" className="ch lt" onClick={() => pick(null)}>Use the usual icon</button>}
      </div>
    </>
  );
}

/** Where the conversation shows one: it opens it, also later. */
export function CanvasCard({ at, block }: { at: Conversation; block: Servo.BlockCommon & Servo.NoteBlock }) {
  const canvases = useStore(at.canvases);
  const { name, title } = block.canvas!;
  const facts = canvases.all.find((it) => it.name === name);
  return (
    <button type="button" className="cvk" data-b={block.order} onClick={() => canvases.opens(name, title)}>
      <span className="cvi"><CanvasIcon of={facts ?? {}} /></span><b className="cut">{spelled(title)}</b><span style={{ flex: 1 }} /><Icon of="CHEV" />
    </button>
  );
}
