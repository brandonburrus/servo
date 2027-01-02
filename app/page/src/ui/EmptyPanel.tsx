import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { frameAt } from "../host/view-at";
import type { Canvases, Leaf } from "../model/canvases";
import type { Conversation, Part } from "../model/conversation";
import type { Host } from "../model/host";
import { longAgo } from "../model/reflection";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { capital } from "../model/words";
import { liveCount } from "./Agents";
import { CanvasIcon } from "./Canvas";
import { Ui } from "./icons";
import { useLight } from "./light";
import { TabIcon } from "./TabIcon";

/** The start of a message that asks for one. The owner finishes it and sends it. */
const IDEAS: { name: string; asks: string; drawn: ReactNode }[] = [
  {
    name: "Chart", asks: "Show this as a chart on a canvas",
    drawn: <><Box at={[22, 38, 12, 18]} /><Box at={[42, 26, 12, 30]} /><Box at={[62, 8, 12, 48]} isLit /><Box at={[82, 32, 12, 24]} /></>,
  },
  {
    name: "Diagram", asks: "Show how this works as a diagram on a canvas",
    drawn: <><Box at={[10, 24, 28, 16]} /><Box at={[50, 6, 28, 16]} isLit /><Box at={[50, 42, 28, 16]} /><Box at={[90, 24, 24, 16]} /><path d="M38 32h6v-18h6M44 32v18h6M78 14h6v18h6M78 50h6v-18" /></>,
  },
  {
    name: "Side by side", asks: "Put the options side by side on a canvas",
    drawn: <><Box at={[14, 8, 42, 48]} /><Box at={[64, 8, 42, 48]} isLit /><path className="in" d="M21 18h20M21 27h28M21 36h24M71 18h20M71 27h28M71 36h24" /></>,
  },
];
function Box({ at: [x, y, width, height], isLit = false }: { at: [number, number, number, number]; isLit?: boolean }) {
  return <rect {...{ x, y, width, height }} rx={3} data-lit={isLit || undefined} />;
}

/** The order of the parts at the bottom, with the one that is always there last. */
const ORDER: Part[] = ["Changes", "Pull requests", "Agents", "Workflow", "Plan", "Terminal", "Browser", "Files"];

/** What the side panel shows while no tab is open: the canvases of the session, ideas for more, and the parts that can be opened. */
export function EmptyPanel({ at, host, isOpen, leavesWide }: { at: Conversation; host: Host; isOpen: boolean; leavesWide: () => void }) {
  const { closed } = useStore(at.canvases);
  const asks = (text: string) => {
    leavesWide();
    // Another idea takes the place of the one before, and never that of what the owner wrote.
    if (IDEAS.some((it) => it.asks === at.draft.trim())) at.write(text);
    else at.puts(text);
    at.toField?.();
  };
  return (
    <div className="em" role="group" aria-label="Nothing is open">
      <div className="scroll emt">
        <div className="emw">
          {closed.length > 0 && (
            <>
              <h3>Canvases<What /></h3>
              <div className="emc">{closed.map((it) => <Preview key={it.name} {...{ at, host, it, isOpen }} />)}</div>
            </>
          )}
          {host.frame && (
            <>
              <h3>Ask for a canvas{!closed.length && <What />}</h3>
              <div className="emi">
                {IDEAS.map(({ name, asks: text, drawn }) => (
                  <button key={name} type="button" title={`Write “${text}” into the message`} onClick={() => asks(text)}>
                    <span className="pv"><svg viewBox="0 0 120 64" aria-hidden>{drawn}</svg></span>{name}
                  </button>
                ))}
              </div>
            </>
          )}
        </div>
      </div>
      <Parts at={at} />
    </div>
  );
}

const What = () => (
  <span className="emq">
    <button type="button" className="ib xs" aria-label="What is a canvas?" aria-describedby="what-is-a-canvas"><Ui of="info" size={14} /></button>
    <span className="glass" role="tooltip" id="what-is-a-canvas">
      <b>What is a canvas?</b>
      <span>A page that Servo makes for you, such as a chart, a diagram, or options side by side.</span>
      <span>It opens in a tab here. Click in it, or ask for changes. If you close its tab, you find it here again.</span>
    </span>
  </span>
);

/** One that was closed, with its page as it is now, half as large. */
function Preview({ at, host, it, isOpen }: { at: Conversation; host: Host; it: Servo.CanvasFacts; isOpen: boolean }) {
  useStore(at.transcript);
  const own = useRef<HTMLButtonElement>(null);
  const [isSeen, setSeen] = useState(false);
  useEffect(() => {
    const eye = new IntersectionObserver((all) => all.some((one) => one.isIntersecting) && setSeen(true));
    eye.observe(own.current!);
    return () => eye.disconnect();
  }, []);
  const name = at.canvases.titleOf(it);
  const shown = at.transcript.loaded.findLast(({ block }) => block.kind === "note" && block.canvas?.name === it.name)?.block.at;
  return (
    <button ref={own} type="button" title={it.about ? spelled(it.about) : undefined} aria-label={name} onClick={() => at.canvases.opens(it.name)}>
      <span className="pv">
        {/* To read that of a plugin can start its server, which is for the owner to ask for. */}
        {it.kind !== "plugin" && host.frame ? isSeen && isOpen && <Page key={it.version} canvases={at.canvases} address={host.frame} name={it.name} />
          : <span className="no"><CanvasIcon of={it} size={22} />{it.about && <span>{spelled(it.about)}</span>}</span>}
      </span>
      <span className="nm"><CanvasIcon of={it} /><span className="cut">{name}</span>{shown && <span className="ago">{capital(longAgo(Date.parse(shown) / 1000))}</span>}</span>
    </button>
  );
}

function Page({ canvases, address, name }: { canvases: Canvases; address: string; name: string }) {
  const theme = useLight() ? "light" : "dark";
  const [leaf, setLeaf] = useState<Leaf | null>(null);
  const [isDrawn, setDrawn] = useState(false);
  useEffect(() => {
    let isGone = false;
    let mine: Leaf | null = null;
    void canvases.previews(name).then((it) => {
      if (!it || isGone) return it?.ends();
      mine = it;
      setLeaf(it);
      void it.drawn.then(() => isGone || setDrawn(true));
    });
    return () => {
      isGone = true;
      mine?.ends();
    };
  }, [canvases, name]);
  useEffect(() => leaf?.themed(theme), [leaf, theme]);
  return leaf && (
    <iframe
      title="" aria-hidden src={frameAt(address, leaf.page.sites)} sandbox="allow-scripts" allow="" referrerPolicy="no-referrer" tabIndex={-1} inert scrolling="no"
      style={{ colorScheme: theme, opacity: isDrawn ? 1 : 0 }} onLoad={(event) => leaf.takes(event.currentTarget, theme)}
    />
  );
}

/** The parts of the panel, each with a word or two about what is in it. */
function Parts({ at }: { at: Conversation }) {
  useStore(at);
  const { set, view } = useStore(at.changes);
  const repository = useStore(at.repository);
  const parts = ORDER.filter((it) => at.closedTabs.includes(it));
  const sum = (key: "added" | "removed") => (view.kind === "session" ? set?.files ?? [] : []).reduce((all, it) => all + (it.counts?.[key] ?? 0), 0);
  const [added, removed] = [sum("added"), sum("removed")];
  const failed = at.pull ? repository.failedOf(at.pull.number) : 0;
  const working = liveCount(at);
  const says: Partial<Record<Part, ReactNode>> = {
    Changes: added + removed > 0 && <><span className="ok">+{added}</span>{removed > 0 && <span className="bad">−{removed}</span>}</>,
    "Pull requests": failed > 0 && <span className="bad">{failed} failed</span>,
    Agents: working > 0 && `${working} working`,
    Terminal: !!at.terminals && <Running key="terminals" of={at.terminals} />,
  };
  return (
    <div className="emb">
      <div className={at.isChat ? "few" : undefined}>
        {parts.map((it) => (
          <button key={it} type="button" onClick={() => at.showPanel(true, it)}>
            <TabIcon of={it} size={20} /><span>{it === "Pull requests" && at.pull ? "Pull request" : it}</span>{!at.isChat && <span className="sy">{says[it]}</span>}
          </button>
        ))}
      </div>
    </div>
  );
}

function Running({ of }: { of: NonNullable<Conversation["terminals"]> }) {
  const count = useStore(of).running.length;
  return count > 0 ? `${count} running` : null;
}
