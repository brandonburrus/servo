import type * as Servo from "servo-protocol";
import { useEffect, useRef, useState } from "react";
import type { Canvases, Failed, Leaf } from "../model/canvases";
import type { Conversation } from "../model/conversation";
import type { Host } from "../model/host";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { useBelow } from "./below";
import { Bar, Coming } from "./Coming";
import { Dialog } from "./Dialog";
import { IconPicker } from "./IconPicker";
import { Icon, ListedIcon, PlainSpaces, Ui, isSpaceIcon } from "./icons";
import { useLight } from "./light";
import { useCopy } from "./Parts";
import { useMenuKeys } from "./RowMenu";

/** Its own icon, from the list that projects have theirs from, or the one of its kind. */
const iconOf = ({ icon, kind }: Partial<Servo.CanvasFacts>) => (icon && isSpaceIcon(icon) ? icon : kind === "plugin" ? "puzzle" : "panels-top-left");
export const CanvasIcon = ({ of, size = 15 }: { of: Partial<Servo.CanvasFacts>; size?: number }) => <ListedIcon of={iconOf(of)} size={size} />;

/** The pages of all open canvases, each in a frame that reaches nothing. They go on while another tab is in front. */
export function CanvasPages({ at, host, front }: { at: Conversation; host: Host; front: string | null }) {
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
  if (!host.frame) return null;
  return (
    <>
      <div className={`cv ${now ? "on" : ""}`} inert={!now}>
        {canvases.open.flatMap((it) => canvases.leavesOf(it.name).map((leaf) => (
          <Frame key={leaf.id} leaf={leaf} host={host} name={canvases.titleOf(it)} theme={theme} isShown={it === now && leaf.isDrawn} />
        )))}
        {now && !canvases.leavesOf(now.name).some((it) => it.isDrawn) && (
          <Coming label="Opening the canvas" className="cvc"><Bar w="46%" h={20} /><Bar w="30%" /><Bar w="100%" h={120} r={12} /><Bar w="88%" /><Bar w="94%" /><Bar w="70%" /></Coming>
        )}
      </div>
      {now && <Errors key={now.name} at={at} canvases={canvases} it={now} />}
      {canvases.link !== null && <Link canvases={canvases} host={host} address={canvases.link} />}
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
      title={name} src={live ? host.live!(Number(new URL(live).port)) : host.frame} sandbox={live ? "allow-scripts allow-same-origin allow-forms" : "allow-scripts"} allow="" referrerPolicy="no-referrer" tabIndex={isShown ? 0 : -1}
      style={{ colorScheme: theme, visibility: isShown ? "visible" : "hidden" }} onLoad={(event) => leaf.takes(event.currentTarget, theme)}
    />
  );
}

/** What went wrong in the page that is in front. It only counts until the owner wants to see it. */
function Errors({ at, canvases, it }: { at: Conversation; canvases: Canvases; it: Servo.CanvasFacts }) {
  const [isOpen, setOpen] = useState(false);
  const [opened, setOpened] = useState<number | null>(null);
  const all = canvases.errorsOf(it.name);
  useEffect(() => setOpened(null), [it.version]);
  if (!all.length) return null;
  return (
    <div className="cve">
      {isOpen && (
        <div className="scroll cvn">
          {all.map((one, n) => <Row key={n} it={one} isOpen={opened === n} press={() => setOpened(opened === n ? null : n)} />)}
        </div>
      )}
      <div className="cvb">
        <button type="button" className="tx" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>
          <Ui of="triangle-alert" size={15} color="var(--bad)" />{all.length === 1 ? "1 error" : `${all.length} errors`}<span className={`cvd ${isOpen ? "up" : ""}`}><Icon of="DOWN" /></span>
        </button>
        <span style={{ flex: 1 }} />
        {it.kind !== "plugin" && <button type="button" className="ch sml" onClick={() => at.puts(`Fix ${all.length === 1 ? "the error" : "the errors"} on the canvas "${it.name}".`)}>Ask to fix</button>}
      </div>
    </div>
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
          <button type="button" className="ib" aria-label={isCopied ? "Copied" : "Copy"} title="Copy" onClick={copy}><Icon of={isCopied ? "CHECK" : "COPY"} /></button>
        </div>
      )}
    </div>
  );
}

/** A page can press its own links, and an address can carry something away, so all of it is shown first. */
function Link({ canvases, host, address }: { canvases: Canvases; host: Host; address: string }) {
  const close = () => canvases.answered();
  return (
    <Dialog title="Open this link?" width={460} close={close}>
      <p className="wgp">A canvas wants to open it in your browser. The address can hold what the page knows.</p>
      <div className="paper cva">{spelled(address)}</div>
      <div className="sbtns">
        <button type="button" className="ch lt" data-first="" onClick={close}>Cancel</button>
        <button type="button" className="ch go" onClick={() => { close(); host.openLink(address); }}>Open</button>
      </div>
    </Dialog>
  );
}

/** What can be opened beside the conversation: the canvases that were closed, and what plugins have. */
export function CanvasMenu({ at }: { at: Conversation }) {
  const { closed } = useStore(at.canvases);
  const [isOpen, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  useBelow(isOpen, () => button.current, keys.ref, "left");
  if (!closed.length) return null;
  const close = () => setOpen(false);
  return (
    <>
      <button ref={button} type="button" className="ib" aria-label="Open a canvas" title="Open a canvas" aria-haspopup="menu" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)} style={{ margin: "0 -4px" }}><Ui of="plus" size={15} /></button>
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed", zIndex: 4 }} onClick={close} />}
      <div
        {...keys} className={`glass pop tl2 ${isOpen ? "on" : ""}`} role="menu" aria-label="Canvases" inert={!isOpen}
        style={{ position: "absolute", zIndex: 5, top: 0, left: 0, width: 260, boxSizing: "border-box", borderRadius: 16, padding: 6, outline: "none" }}
      >
        {closed.map((it) => (
          <button key={it.name} type="button" role="menuitem" className="opt" title={it.about ? spelled(it.about) : undefined} onClick={() => { close(); at.canvases.opens(it.name); }}>
            <CanvasIcon of={it} /><span className="cut">{at.canvases.titleOf(it)}</span>
          </button>
        ))}
      </div>
    </>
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
    <button type="button" className="cvk" data-b={block.order} onClick={() => canvases.opens(name)}>
      <span className="cvi"><CanvasIcon of={facts ?? {}} /></span><b className="cut">{spelled(title)}</b><span style={{ flex: 1 }} /><Icon of="CHEV" />
    </button>
  );
}
