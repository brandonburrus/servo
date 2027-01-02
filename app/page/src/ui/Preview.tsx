import { type ReactNode, useContext, useEffect, useMemo, useRef, useState } from "react";
import { isCalmPage } from "../model/blocks";
import { drawingOf, previewed } from "../model/preview";
import { LinkAsked } from "./Canvas";
import { CopyButton, useCut } from "./Box";
import { useLight } from "./light";
import { PullsNear } from "./PullLinks";
import { OpenLink, Unended } from "./Rich";

/** What a code looks like, and the code itself. `lines` has its rows, of which some wait for a button. */
export function Seen({ code, title, count, lines, starts, className = "", children }: {
  code: string; title: ReactNode; count: number; lines: (isOut: (at: number) => boolean) => ReactNode;
  /** Whether it shows before anybody asked. */
  starts: boolean; className?: string;
  /** What it looks like, and whether somebody asked for it. Nothing when it can't be shown. */
  children: ((isAsked: boolean) => ReactNode) | null;
}) {
  const own = useRef<HTMLFieldSetElement>(null);
  const cut = useCut(count, own);
  const [chosen, choose] = useState<boolean | null>(null);
  const shows = !!children && !cut.isSought && (chosen ?? starts);
  return (
    <fieldset className={`cb ${!shows && cut.isCut ? "cut1" : ""} ${className}`} ref={own} data-seek>
      <legend>{title}</legend>
      <div className="cbh">
        {children && <button type="button" className="tx" aria-pressed={!shows} onClick={() => choose(!shows)}>{shows ? "Show code" : "Show preview"}</button>}
        <CopyButton text={() => code} name="Copy the code" />
      </div>
      {/* A search counts the words of the code also while the preview is shown. */}
      <pre hidden={shows}>{lines(cut.isOut)}</pre>
      {shows && children(!!chosen)}
      {!shows && cut.button}
    </fieldset>
  );
}

/** A drawing or a page, and its code. */
export function Preview({ code, isPage, ...rest }: { code: string; isPage: boolean; title: ReactNode; count: number; lines: (isOut: (at: number) => boolean) => ReactNode }) {
  const isOpen = useContext(Unended);
  const frame = useContext(PullsNear)?.desk.host.frame;
  const isLight = useLight();
  const drawing = useMemo(() => (isPage || isOpen ? null : drawingOf(code, isLight)), [code, isPage, isOpen, isLight]);
  const canShow = !isOpen && (isPage ? !!frame : !!drawing);
  // A page with scripts could keep the app busy each time the conversation opens, so it waits for a click.
  return (
    <Seen code={code} {...rest} starts={!isPage || isCalmPage(code)}>
      {canShow ? (isAsked) => (drawing ? <Drawn it={drawing} /> : <Page key={`${!isAsked} ${code}`} code={code} frame={frame!} isStill={!isAsked} />) : null}
    </Seen>
  );
}

/** As a picture, it runs nothing and loads nothing. */
function Drawn({ it }: { it: NonNullable<ReturnType<typeof drawingOf>> }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    const url = URL.createObjectURL(new Blob([it.source], { type: "image/svg+xml" }));
    setUrl(url);
    return () => URL.revokeObjectURL(url);
  }, [it.source]);
  return (
    <div className={`prv ${it.isDark ? "prl" : ""}`}>
      <img alt="The drawing" src={url ?? undefined} style={{ width: it.width, aspectRatio: `${it.width} / ${it.height}` }} />
    </div>
  );
}

/** In the frame of canvases, where it reaches nothing. */
function Page({ code, frame, isStill }: { code: string; frame: string; isStill: boolean }) {
  const openLink = useContext(OpenLink);
  const own = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState(() => previewed.heightOf(code));
  const [link, setLink] = useState<string | null>(null);
  const ends = useRef<(() => void) | null>(null);
  useEffect(() => () => ends.current?.(), []);
  return (
    <>
      <iframe
        ref={own} className="pvf" title="The page" src={frame} sandbox="allow-scripts" allow="" referrerPolicy="no-referrer" style={{ height }}
        onLoad={({ currentTarget }) => {
          // It loads once more as it becomes the page.
          ends.current ??= previewed.gives(currentTarget, code, isStill, {
            isHigh: setHeight,
            // A page can press its own links. Only one that somebody clicked in has the keyboard.
            opens: (url) => document.activeElement === own.current && setLink((was) => was ?? url),
          });
        }}
      />
      {link !== null && <LinkAsked says="This page wants to open it in your browser." address={link} close={() => setLink(null)} open={() => openLink(link)} />}
    </>
  );
}
