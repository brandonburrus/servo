import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Store, useStore } from "../model/store";

/** The card under a link of a conversation: what it leads to, before a click. */

const WAIT = 250;
const STAYS = 160;
/** When it is read, so that it is mostly there once the card opens. */
const READS = 80;
const GAP = 6;
const EDGE = 8;

interface Over {
  it: Element;
  /** What it is about. */
  of: object;
  draw: () => ReactNode;
}

class Tips extends Store {
  over: Over | null = null;
  private timers: ReturnType<typeof setTimeout>[] = [];
  stays = () => {
    this.timers.forEach(clearTimeout);
    this.timers = [];
  };
  enter(over: Over, read?: () => void) {
    this.stays();
    this.timers = [
      ...(read ? [setTimeout(read, READS)] : []),
      setTimeout(() => {
        if (!over.it.isConnected) return;
        this.over = over;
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
  leaves(of: object) {
    if (this.over?.of === of) this.hide();
  }
}
export const tips = new Tips();

/** What a link leads to, under it, or over it where there is no room. The pointer may go onto it. */
export function LinkCard() {
  const { over } = useStore(tips);
  return over && createPortal(over.draw(), document.querySelector(".sv")!);
}

/** The card itself. `height` is another one whenever what is in it can have another height. */
export function CardAt({ it, label, height, children }: { it: Element; label: string; height?: unknown; children: ReactNode }) {
  const own = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState({ left: 0, top: 0 });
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
  }, [it, height]);
  useEffect(() => {
    window.addEventListener("scroll", tips.hide, true);
    return () => window.removeEventListener("scroll", tips.hide, true);
  }, []);
  return <div ref={own} className="glass lkc" role="tooltip" aria-label={label} style={at} onMouseEnter={tips.stays} onMouseLeave={tips.leave}>{children}</div>;
}
