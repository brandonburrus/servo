import { useLayoutEffect, useRef } from "react";
import type { Finder, Offer, Offers, Source } from "../model/offers";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { ComingRows } from "./Coming";

/**
 * The list that slides out from behind the top edge of the message field. The field itself never changes. It
 * stands in the field's `.fbox`, before the field.
 */
export function Offered({ finder }: { finder: Finder }) {
  useStore(finder);
  const last = useRef<{ offers: Offers; source: Source; typed: string } | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const { isOpen, offers, source, asked, at } = finder;
  // It keeps what it showed while it slides back.
  if (isOpen) last.current = { offers: offers!, source: source!, typed: asked!.typed };
  const shown = last.current;
  const byPointer = useRef(false);
  useLayoutEffect(() => {
    if (!isOpen) return;
    const box = list.current!;
    if (at <= 0) box.scrollTop = 0;
    else if (!byPointer.current) box.querySelector(".lrow.on")?.scrollIntoView({ block: "nearest" });
    byPointer.current = false;
  }, [isOpen, at, offers]);
  // A list that slides under a pointer at rest does not take its row.
  const spot = useRef("");
  return (
    <div className={`lst ${isOpen ? "open" : ""}`} inert={!isOpen} style={{ "--nw": `${shown?.source.nameWidth ?? 116}px` } as React.CSSProperties}>
      <div className="lsk">
        <div className="lsp" role="listbox" aria-label={shown?.source.label} id="offered">
          <div ref={list} className="scroll lsc">
            {shown?.offers.rows.map((it, n, all) => (
              <Row
                key={it.id} offer={it} typed={shown.typed} isOn={isOpen && n === at}
                head={it.group && it.group !== all[n - 1]?.group ? it.group : null}
                over={(event) => {
                  const now = `${event.screenX},${event.screenY}`;
                  const isMoved = spot.current !== "" && spot.current !== now;
                  spot.current = now;
                  if (!isMoved || n === at) return;
                  byPointer.current = true;
                  finder.point(n);
                }}
                take={() => finder.take(n)}
              />
            ))}
            {shown && !shown.offers.rows.length && (shown.offers.isComing ? <ComingRows label={shown.offers.none} as="lrow" icon={16} rows={[120, 164, 96]} /> : <p className="lno">{shown.offers.none}</p>)}
          </div>
        </div>
      </div>
    </div>
  );
}

function Row({ offer, typed, isOn, head, over, take }: {
  offer: Offer; typed: string; isOn: boolean; head: string | null;
  over: (event: React.MouseEvent) => void; take: () => void;
}) {
  const { drawing } = offer;
  const name = spelled(offer.name);
  const from = typed ? name.toLowerCase().indexOf(typed.toLowerCase()) : -1;
  return (
    <>
      {head && <h3 className="mh">{head}</h3>}
      <button
        type="button" className={`lrow ${isOn ? "on" : ""} ${offer.note ? "two" : ""}`} role="option" aria-selected={isOn} tabIndex={-1}
        // The field keeps the keyboard.
        onMouseDown={(event) => event.preventDefault()} onMouseMove={over} onClick={take}
      >
        {"src" in drawing ? (
          <img src={drawing.src} alt="" width="18" height="18" style={{ flex: "none", margin: "0 -1px" }} />
        ) : (
          <svg
            className={drawing.isSolid ? "solid" : ""} aria-hidden width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor"
            strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" style={{ flex: "none", color: drawing.color ?? "var(--dim)" }}
          >
            <path d={drawing.path} />
          </svg>
        )}
        <span className="lnm">
          {from < 0 ? name : <>{name.slice(0, from)}<b>{name.slice(from, from + typed.length)}</b>{name.slice(from + typed.length)}</>}
        </span>
        <span className="cut lds">{offer.note && spelled(offer.note)}</span>
        {offer.tags?.map((it, n) => <span key={n} className="ltg" style={it.color ? { color: it.color } : {}}>{spelled(it.text)}</span>)}
      </button>
    </>
  );
}
