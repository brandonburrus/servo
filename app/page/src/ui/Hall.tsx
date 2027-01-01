import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Desk } from "../model/desk";
import { BYS, type By, type Hall as Model } from "../model/hall";
import { quickly } from "../model/manage";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { callIn } from "../model/calls";
import { CHATS, CHATS_SPACE, type Item, STATES, type State } from "../model/sidebar";
import { useStore } from "../model/store";
import { ago } from "../model/words";
import type icons from "../design/ui.json";
import { GAP } from "./below";
import { type About, Tone, aboutOf } from "./About";
import { ComingRows } from "./Coming";
import { Icon, SpaceIcon, Ui } from "./icons";
import { NameField } from "./NameField";
import { RowMenu, useMenuKeys } from "./RowMenu";
import { PullIcon } from "./PullParts";
import { CallIcon } from "./CallIcon";
import { MARKS } from "./Sidebar";

/** The page with all sessions, in the place of a conversation. */
export function Hall({ hall, desk, place }: { hall: Model; desk: Desk; place: Place }) {
  useStore(hall);
  useStore(hall.search);
  useStore(desk);
  const manage = useStore(desk.manage);
  const box = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ item: Item; x: number; y: number } | null>(null);
  useLayoutEffect(() => {
    box.current!.scrollTop = hall.top;
  }, [hall]);

  const groups = hall.groups();
  const { picked } = hall;
  const isPicking = picked.length > 0;
  const space = hall.root ? desk.space(hall.root) : null;
  const isAtWork = picked.some((it) => !manage.canGo(it));
  const ids = picked.map((it) => it.id);
  const row = (item: Item): RowProps => ({
    item, desk, showsSpace: !hall.root, isPicked: hall.picks.has(item.id), isPicking,
    open: () => place.open(item.id), pick: () => hall.pick(item.id),
    menu: (event) => {
      event.preventDefault();
      const at = box.current!.parentElement!.getBoundingClientRect();
      setMenu({ item, x: Math.min(event.clientX - at.left, at.width - 214), y: event.clientY - at.top });
    },
    rename: manage.renames?.id === item.id && manage.renames.at === "all" ? (name) => void manage.renamed(item.id, name) : null,
  });
  let room = hall.most;
  const total = groups.reduce((sum, it) => sum + it.items.length, 0);

  return (
    <>
      <div
        ref={box} className="in hall scroll" style={{ position: "absolute", inset: "60px 0 0", overflow: "auto" }}
        onScroll={(event) => {
          const it = event.currentTarget;
          hall.top = it.scrollTop;
          if (total > hall.most && it.scrollTop + it.clientHeight > it.scrollHeight - 800) hall.more();
        }}
      >
        <div className="hin">
          <div className="hbar">
            <label className="well">
              <Icon of="FIND" />
              <input
                ref={field} type="text" data-find aria-label="Search sessions" placeholder="Search names and messages" spellCheck={false}
                value={hall.text} onChange={(event) => hall.set({ text: event.target.value })}
              />
            </label>
            <Choose
              name="Project" isOpen={open === "space"} flip={() => setOpen(open === "space" ? null : "space")} label={space?.name ?? "Every project"}
              {...(space ? { icon: <SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={15} />, clear: () => hall.set({ root: null }) } : {})}
              options={[
                { name: "Every project", isOn: !hall.root, pick: () => hall.set({ root: null }) },
                ...[CHATS_SPACE, ...desk.lists.groups].map((it) => ({
                  name: it.name, isOn: it.root === hall.root, pick: () => hall.set({ root: it.root }),
                  icon: <SpaceIcon icon={it.icon} color={it.color} size={15} />,
                })),
              ]}
            />
            <Choose
              name="State" isOpen={open === "state"} flip={() => setOpen(open === "state" ? null : "state")} label={hall.state ? STATES[hall.state] : "Any state"} isSet={!!hall.state}
              options={[
                { name: "Any state", isOn: !hall.state, pick: () => hall.set({ state: null }) },
                ...(Object.entries(STATES) as [State, string][]).map(([state, name]) => ({ name, isOn: state === hall.state, pick: () => hall.set({ state }) })),
              ]}
            />
            <Choose
              name="Group by" isOpen={open === "by"} flip={() => setOpen(open === "by" ? null : "by")} label={`By ${BYS[hall.by].toLowerCase()}`}
              options={(Object.entries(BYS) as [By, string][]).map(([by, name]) => ({ name, isOn: by === hall.by, pick: () => hall.set({ by }) }))}
            />
            <span style={{ flex: 1 }} />
            <button type="button" className="ch lt" onClick={() => place.newHere()}>{hall.root === CHATS ? "New chat" : "New session"}</button>
          </div>
          {groups.map((it) => {
            const items = it.items.slice(0, Math.max(0, room));
            room -= items.length;
            if (!items.length) return null;
            return (
              <section key={it.id} aria-label={it.name}>
                <h3 className="ph">{it.name} <span className="sm2" style={{ fontWeight: 400, marginLeft: 4 }}>{it.items.length}</span></h3>
                {it.isBig
                  ? <div className="hgr">{items.map((one) => <Card key={one.id} {...row(one)} />)}</div>
                  : <div className="hrs">{items.map((one) => <Row key={one.id} {...row(one)} />)}</div>}
              </section>
            );
          })}
          {!groups.length && (hall.search.isBusy ? <ComingRows label="Searching what was said" as="skf" icon={16} end={48} rows={[220, 170, 260, 190]} /> : (
            <p style={{ margin: "60px auto", color: "var(--dim)" }}>
              {hall.text || hall.state ? "No session matches." : "No sessions yet."}
            </p>
          ))}
        </div>
      </div>
      {isPicking && (
        <div className="glass hact in" role="toolbar" aria-label="Selected sessions">
          <span className="num" style={{ color: "var(--ink)", padding: "0 6px 0 8px" }}>{picked.length} selected</span>
          <Act name="Stop" icon="circle-stop" isOff={!isAtWork} does={() => manage.stop(picked.filter((it) => !manage.canGo(it)).map((it) => it.id))} />
          <Act name="Archive" icon="archive" isOff={isAtWork || picked.every((it) => it.isArchived)} does={() => { hall.pickNone(); void manage.archive(ids); }} />
          <Act name="Export…" icon="share" does={() => manage.export(ids)} />
          <Act name="Delete…" icon="trash" isOff={isAtWork} does={() => manage.delete(ids)} />
          <button type="button" className="ib sm" aria-label="Select none" onClick={() => hall.pickNone()}><Icon of="X" /></button>
        </div>
      )}
      {menu && (
        <>
          <button type="button" className="veil" aria-label="Close" onClick={() => setMenu(null)} onContextMenu={(event) => { event.preventDefault(); setMenu(null); }} />
          <RowMenu desk={desk} place={place} item={menu.item} x={menu.x} y={menu.y} at="all" close={() => setMenu(null)} />
        </>
      )}
    </>
  );
}

const Act = ({ name, icon, isOff = false, does }: { name: string; icon: keyof typeof icons; isOff?: boolean; does: () => void }) => (
  <button type="button" className="tx" disabled={isOff} onClick={does}><Ui of={icon} size={15} />{name}</button>
);

function Choose({ name, label, icon, isSet = false, isOpen, flip, clear, options }: {
  name: string; label: string; icon?: ReactNode; isSet?: boolean; isOpen: boolean; flip: () => void; clear?: () => void;
  options: { name: string; isOn: boolean; icon?: ReactNode; pick: () => void }[];
}) {
  const keys = useMenuKeys<HTMLSpanElement>(isOpen);
  return (
    <span className="hm">
      <button type="button" className={`ch lt hmb ${clear ? "has" : ""} ${isSet ? "pick" : ""}`} aria-label={`${name}: ${label}`} aria-expanded={isOpen} onClick={flip}>
        {icon}<span className="cut" style={{ maxWidth: 160 }}>{label}</span><Icon of="DOWN" />
      </button>
      {clear && <button type="button" className="ib sm" aria-label="Show every project" title="Show every project" onClick={clear}><Icon of="X" /></button>}
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={flip} />}
      <span
        {...keys} className={`glass pop tl2 scroll ${isOpen ? "on" : ""}`} role="group" aria-label={name} inert={!isOpen}
        style={{ position: "absolute", top: `calc(100% + ${GAP}px)`, left: 0, width: 196, maxHeight: "60vh", overflowY: "auto", borderRadius: 16, padding: 6, zIndex: 5, boxSizing: "border-box", outline: "none" }}
      >
        {options.map((it, n) => (
          <button key={n} type="button" className="opt" aria-pressed={it.isOn} onClick={() => { flip(); it.pick(); }}>
            {it.icon}<span className="cut" style={{ flex: 1, textAlign: "left" }}>{it.name}</span>{it.isOn && <Icon of="TICK" />}
          </button>
        ))}
      </span>
    </span>
  );
}

interface RowProps {
  item: Item;
  desk: Desk;
  showsSpace: boolean;
  isPicked: boolean;
  isPicking: boolean;
  open: () => void;
  pick: () => void;
  menu: (event: React.MouseEvent) => void;
  rename: ((name: string | null) => void) | null;
}

/** What a card or a row says beyond the list, once it is in view. Each reads the log of its session, so the others wait. */
function useAbout(desk: Desk, item: Item): [React.RefObject<HTMLDivElement | null>, About] {
  const own = useRef<HTMLDivElement>(null);
  const [isSeen, setSeen] = useState(false);
  useEffect(() => {
    const eye = new IntersectionObserver(([it]) => setSeen(it!.isIntersecting), { rootMargin: "100px" });
    eye.observe(own.current!);
    return () => eye.disconnect();
  }, []);
  useEffect(() => {
    // Not for each of the rows that fly by.
    if (!isSeen) return;
    const timer = setTimeout(() => desk.manage.about(item.id), 100);
    return () => clearTimeout(timer);
  }, [isSeen, item.id, item.state, item.used, item.line]);
  return [own, aboutOf(desk, item, desk.manage.known(item.id))];
}

const Check = ({ item, isPicked, isPicking, pick }: RowProps) => (
  <button
    type="button" className={`ckb ${isPicked ? "on" : ""} ${isPicking ? "any" : ""}`} role="checkbox" aria-checked={isPicked}
    aria-label={`Select ${item.name}`} onClick={pick}
  >
    <Icon of="TICK" />
  </button>
);
const Where = ({ item, desk, size }: { item: Item; desk: Desk; size: number }) => {
  const space = desk.space(item.root);
  return <><SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={size} /><span className="cut">{space.name}</span></>;
};

/** What `item` calls for, or how it stands. */
function Marked({ item, desk }: Pick<RowProps, "item" | "desk">) {
  const call = callIn(desk, item);
  return call ? <CallIcon of={call.kind} /> : item.mark && MARKS[item.mark][0];
}

function Card(it: RowProps) {
  const { item, desk, open, rename } = it;
  const [own, about] = useAbout(desk, item);
  const [isAnswered, setAnswered] = useState(false);
  const details = desk.manage.known(item.id);
  const needs = item.mark === "needsYou";
  const quick = needs ? quickly(details?.ask ?? null) : null;
  useEffect(() => setAnswered(false), [details?.ask, item.since]);
  const answer = (choice: "no" | "once") => (event: React.MouseEvent) => {
    // The second press of a double click is for nothing.
    if (event.detail > 1 || !quick) return;
    setAnswered(true);
    void desk.manage.answer(item.id, quick[choice]);
  };
  const end = <><span className="num">{ago(item.used)}</span><Check {...it} /></>;
  return (
    <article ref={own} className={`hcd ${it.isPicked ? "on" : ""}`} aria-label={item.name}>
      <button type="button" className="hop" aria-label={`Open ${item.name}`} onClick={open} onContextMenu={it.menu} />
      {it.showsSpace && <div className="hct"><Where item={item} desk={desk} size={14} /><span style={{ flex: 1 }} />{end}</div>}
      <div className="hcn">
        {rename ? <div style={{ position: "relative", display: "flex", flex: 1 }}><NameField name={item.name} label="Name of the session" done={rename} /></div>
        : <h4 className="cut">{item.name}</h4>}
        {!it.showsSpace && <div className="hct">{end}</div>}
      </div>
      <div className="hcs"><span className="st"><Marked item={item} desk={desk} /></span><span className="cut" title={about.state}>{about.state}</span></div>
      {about.command && <code className={`cmd ${quick ? "all" : "clamp"}`}>{about.command}</code>}
      {about.text && <p className="hcp">{spelled(about.text)}</p>}
      <div className="hcf">
        {item.branch && <span style={{ minWidth: 0, flex: "0 1 auto" }}><Ui of={about.isWorktree ? "folder-git-2" : "git-branch"} size={14} color="var(--dim)" /><span className="cut">{item.branch}</span></span>}
        {about.files > 0 && <span><Ui of="file-diff" size={14} color="var(--dim)" />{about.adds && <b><Tone of="ok">{about.adds}</Tone></b>}{about.dels && <b><Tone of="bad">{about.dels}</Tone></b>}</span>}
        {about.runs && <span><Ui of="diamond" size={14} color="var(--dim)" />{about.runs.replace(" and ", ", ")}</span>}
        <span style={{ flex: 1 }} /><span className="num">{about.cost}</span>
      </div>
      {quick && (
        <div className="hca">
          <button type="button" className="ch sml" disabled={isAnswered} onClick={answer("no")}>No</button><span style={{ flex: 1 }} />
          <button type="button" className="ch sml lt" onClick={open}>Open</button>
          <button type="button" className="ch sml go" disabled={isAnswered} onClick={answer("once")}>Once</button>
        </div>
      )}
    </article>
  );
}

function Row(it: RowProps) {
  const { item, desk, rename } = it;
  const [own, about] = useAbout(desk, item);
  return (
    <div ref={own} className={`hrw ${it.isPicked ? "on" : ""}`} role="group" aria-label={item.name} style={item.isArchived ? { opacity: 0.6 } : {}}>
      <button type="button" className="hop" aria-label={`Open ${item.name}`} onClick={it.open} onContextMenu={it.menu} />
      <Check {...it} />
      <span className="st"><Marked item={item} desk={desk} /></span>
      {rename ? <span style={{ position: "relative", display: "flex" }}><NameField name={item.name} label="Name of the session" done={rename} /></span> : <span className="cut hn">{item.name}</span>}
      <span className="hw">{it.showsSpace && <Where item={item} desk={desk} size={14} />}</span>
      <span className="hb" style={{ display: "flex", alignItems: "center", gap: 6 }}>{item.pull && <PullIcon of={item.pull} isMerging={item.pull.isMerging} size={14} />}<span className="cut">{item.branch}</span></span>
      <span className="num hd2"><Tone of="ok">{about.adds}</Tone> <Tone of="bad">{about.dels}</Tone></span>
      <span className="num hc2">{about.cost}</span>
      <span className="num ht">{ago(item.used)}</span>
    </div>
  );
}
