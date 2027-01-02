import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Desk } from "../model/desk";
import { spelled } from "../model/seen";
import { callIn } from "../model/calls";
import { useStore } from "../model/store";
import { ago } from "../model/words";
import type icons from "../design/ui.json";
import { type About, Tone, aboutOf, countOf } from "./About";
import { SpaceIcon, Ui } from "./icons";
import { PullIcon } from "./PullParts";
import { CallIcon } from "./CallIcon";
import { MARKS } from "./Sidebar";
import { heat } from "./Under";

const WAIT = 500;
const STAYS = 120;
/** When what it shows is read, so that it is mostly there once the card opens. */
const READS = 150;

interface Shown {
  id: string;
  top: number;
  /** It was open for another row, so it glides here. */
  glides: boolean;
}

/** The card beside a row. It comes after half a second, and at once on the next row while it is open. */
export function useHover() {
  const [shown, setShown] = useState<Shown | null>(null);
  const [reads, setReads] = useState<string | null>(null);
  const now = useRef(shown);
  now.current = shown;
  const timers = useRef<ReturnType<typeof setTimeout>[]>([]);
  return useMemo(() => {
    const clear = () => {
      timers.current.forEach(clearTimeout);
      timers.current = [];
    };
    const later = (does: () => void, ms: number) => timers.current.push(setTimeout(does, ms));
    const hide = () => {
      clear();
      setShown(null);
      setReads(null);
    };
    const out = () => {
      clear();
      if (now.current) later(hide, STAYS);
    };
    return {
      hide, out,
      over(id: string, row: Element) {
        clear();
        const open = () => row.isConnected && setShown({ id, top: row.getBoundingClientRect().top, glides: now.current !== null });
        if (now.current) return void open();
        later(() => setReads(id), READS);
        later(open, WAIT);
      },
      /** The pointer may go onto the card and stay there. */
      card: (desk: Desk) => <HoverCard desk={desk} shown={now.current} reads={reads} enter={clear} leave={out} />,
    };
  }, [reads, shown]);
}

const EDGE = 8;

function HoverCard({ desk, shown, reads, enter, leave }: {
  desk: Desk; shown: Shown | null; reads: string | null; enter: () => void; leave: () => void;
}) {
  const manage = useStore(desk.manage);
  const own = useRef<HTMLDivElement>(null);
  const last = useRef<Shown | null>(null);
  const [top, setTop] = useState(0);
  const id = shown?.id ?? reads;
  useEffect(() => {
    if (id) manage.about(id);
  }, [id, manage.version, desk.version]);
  if (shown) last.current = shown;
  const at = shown ?? last.current;
  const item = at && desk.item(at.id);
  const details = at && manage.known(at.id);
  // What it needs is nearly always there. Without it the card would grow under the pointer.
  const isOn = !!shown && !!item && !!details;
  useLayoutEffect(() => {
    if (!at || !own.current) return;
    setTop(Math.max(EDGE, Math.min(at.top, innerHeight - EDGE - own.current.offsetHeight)));
  }, [at?.id, at?.top, manage.version]);
  if (!at || !item) return null;
  const it = aboutOf(desk, item, details);
  const space = desk.space(item.root);
  const call = callIn(desk, item);
  return (
    <div
      ref={own} className={`glass hcard ${isOn ? "on" : ""} ${at.glides ? "go" : ""}`} role="tooltip" aria-label="About this session"
      onMouseEnter={enter} onMouseLeave={leave} style={{ top }}
    >
      <div style={{ display: "flex", alignItems: "baseline", gap: 12 }}>
        <span style={{ flex: 1, minWidth: 0, fontSize: 15, lineHeight: "20px", fontWeight: 600, textWrap: "balance", overflowWrap: "anywhere" }}>{item.name}</span>
        <span className="t" style={{ fontSize: 12 }}>{ago(item.used)}</span>
      </div>
      <div style={{ display: "flex", gap: 7, marginTop: 3, fontSize: 13, lineHeight: "18px" }}>
        <span className="st">{call ? <CallIcon of={call.kind} /> : MARKS[item.mark ?? "finished"][0]}</span><span style={{ minWidth: 0, overflowWrap: "anywhere" }}>{it.state}</span>
      </div>
      {it.command && <code className="cmd clamp" style={{ marginTop: 9, fontSize: 12 }}>{it.command}</code>}
      {it.text && <p className="hsay">{it.isOwner && <span style={{ color: "var(--dim)" }}>You: </span>}{spelled(it.text)}</p>}
      <div className="sepl" style={{ margin: "12px 0 9px" }} />
      <div className="fact"><SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={15} /><span className="cut">{space.name}</span></div>
      {item.branch && <Fact icon={it.isWorktree ? "folder-git-2" : "git-branch"} name={item.branch} note={it.isWorktree ? "Worktree" : ""} />}
      {item.pull && <div className="fact"><PullIcon of={item.pull} isMerging={item.pull.isMerging} size={15} /><span className="cut">{spelled(item.pull.title)}</span><span style={{ flex: 1 }} /><span style={{ color: "var(--dim)" }}>#{item.pull.number}</span></div>}
      {it.files > 0 && <Fact icon="file-diff" name={countOf(it.files, "file")} it={it} />}
      {it.runs && <Fact icon="diamond" name={`${it.runs} running`} />}
      {item.from === "terminal" && <Fact icon="square-terminal" name="Started in the terminal" />}
      {item.from === "automation" && <Fact icon="clock" name="Started in an automation" />}
      {(it.model || it.cost || it.context !== null) && (
        <>
          <div className="sepl" style={{ margin: "9px 0 10px" }} />
          <div style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12, lineHeight: "18px", color: "var(--dim)", fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap" }}>
            <span className="cut">{it.model}</span><span>{it.effort}</span><span style={{ flex: 1 }} />
            <span style={{ marginRight: it.context === null ? 0 : 6 }}>{it.cost}</span>
            {it.context !== null && (
              <>
                <svg aria-hidden width="16" height="16" viewBox="0 0 20 20" fill="none" strokeWidth="3" style={{ transform: "rotate(-90deg)", flex: "none" }}>
                  <circle cx="10" cy="10" r="7.6" style={{ stroke: "var(--fill2)" }} />
                  <circle cx="10" cy="10" r="7.6" pathLength="100" strokeDasharray={`${it.context} 100`} strokeLinecap="round" style={{ stroke: heat(it.context) }} />
                </svg>
                <span>{it.context}% full</span>
              </>
            )}
          </div>
        </>
      )}
    </div>
  );
}

const Fact = ({ icon, name, note = "", it }: { icon: keyof typeof icons; name: string; note?: string; it?: About }) => (
  <div className="fact">
    <Ui of={icon} size={15} color="var(--dim)" /><span className="cut">{name}</span><span style={{ flex: 1 }} />
    {note && <span style={{ color: "var(--dim)" }}>{note}</span>}
    {it?.adds && <Tone of="ok">{it.adds}</Tone>}{it?.dels && <Tone of="bad">{it.dels}</Tone>}
  </div>
);
