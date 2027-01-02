import type { ReactNode } from "react";
import { type Began, type Lead, handedOff, widgetOf } from "../model/began";
import type { Conversation } from "../model/conversation";
import type { Handoff } from "../model/desk";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { apart, bitsOf } from "../model/widgets";
import { Icon, Line, Logo, Ui } from "./icons";
import { useCopy } from "./Parts";
import { Bits } from "./Widgets";

const Drawn = ({ it, size }: { it: Lead["drawing"]; size: number }) => (it.isSolid
  ? <svg aria-hidden width={size} height={size} viewBox="0 0 16 16" fill="currentColor"><path d={it.path} /></svg>
  : <Line d={it.path} size={size} />);

/** The command at the start of a message. */
export const LeadText = ({ lead, text, size }: { lead: Lead; text: string; size: number }) => (
  <span className={`stk${lead.tone ? ` sy-${lead.tone}` : ""}`}>
    <Drawn it={lead.drawing} size={size} />
    {lead.says ? <span className="mfd sycn" data-says={lead.says}><span className="hid">{spelled(text.slice(0, lead.length))}</span></span> : spelled(text.slice(0, lead.length))}
  </span>
);

const Head = ({ it, children }: { it: Began; children?: ReactNode }) => (
  <header><Drawn it={{ path: it.icon, isSolid: !!it.isSolid }} size={15} /><b className="cut" title={spelled(it.command)}>{spelled(it.title)}</b>{children}</header>
);

/** What a widget is to be, and the widget itself once it is on. */
function WidgetCard({ it, at, order, words }: { it: Began; at: Conversation; order: number | undefined; words: ReactNode }) {
  useStore(at.transcript);
  const widgets = useStore(at.widgets);
  const name = order === undefined ? null : widgetOf(at.transcript.loaded, order);
  const shown = name === null ? undefined : widgets.all.find((one) => one.name === name);
  const row = shown?.line?.[0] ?? shown?.entry;
  return (
    <>
      <Head it={it}>{shown && <button type="button" className="sys" title="Open your widgets" onClick={() => at.opensWidgets()}>On</button>}</Head>
      <div className={`syo${shown ? " on" : ""}`}>
        <p className="syt mkd">{words}</p>
        {row && <div className="syw"><Bits bits={apart(bitsOf(row, true)).bits} /></div>}
      </div>
    </>
  );
}

function Model({ selector, at }: { selector: string; at: Conversation }) {
  const manage = useStore(at.manage);
  return <><span className="syl"><Logo provider={selector.split("/")[0]!} /></span><span className="sys cut">{spelled(manage.modelName(selector))}</span></>;
}

function PullNumber({ it, at }: { it: Began; at: Conversation }) {
  const canOpen = useStore(at.repository).isShown;
  return <button type="button" className="sys" title="Open the pull request" disabled={!canOpen} onClick={() => at.opensToFix(it.pull!, null)}>{it.side}</button>;
}

/** What a command began, as a card. `words` is what was typed, with what it names. */
export function BeganCard({ it, at, order, words, foot }: { it: Began; at: Conversation; order?: number | undefined; words: ReactNode; foot?: ReactNode }) {
  const { side, lines = [], values = [], ticks = [], used } = it;
  return (
    <section className={`sym${it.tone ? ` sy-${it.tone}` : ""}`} aria-label={spelled(it.title)}>
      {it.isWidget ? <WidgetCard it={it} at={at} order={order} words={words} /> : (
        <>
          <Head it={it}>
            {it.model && <Model selector={it.model} at={at} />}
            {it.pull !== undefined ? <PullNumber it={it} at={at} /> : side && <span className={`sys cut${it.isGood ? " good" : ""}`}>{side}</span>}
          </Head>
          {words && <p className={`syt mkd${it.isGoal ? " syb" : ""}`}>{words}</p>}
          {lines.length > 0 && (
            <div className="syr">{lines.map((line) => (
              <div key={line.icon} className={`${line.isCode ? "code" : ""} ${line.isGood ? "ok" : ""}`}>
                <Ui of={line.icon} size={15} /><span className="cut" title={spelled(line.text)}>{spelled(line.text)}</span>
                {line.end && <i>{line.end}</i>}
                {line.counts && <i><span style={{ color: "var(--ok)" }}>+{line.counts[0]}</span> <span style={{ color: "var(--bad)" }}>−{line.counts[1]}</span></i>}
              </div>
            ))}</div>
          )}
          {values.length > 0 && <div className="syr">{values.map(([name, value]) => <div key={name} className="kv"><span className="cut">{spelled(name)}</span><i>{spelled(value)}</i></div>)}</div>}
          {ticks.length > 0 && <div className="syk">{ticks.map((one) => <span key={one}><Icon of="CHECK" />{one}</span>)}</div>}
          {it.note && <p className="syn">{it.note}</p>}
          {used && <div className="syp"><div><i style={{ width: `${used.part * 100}%` }} /></div><span>{used.turns}</span><span>{used.cost}</span></div>}
        </>
      )}
      {foot}
    </section>
  );
}

/** Where the work went on in another session, which it leads to. */
export function HandoffCard({ it, at }: { it: Handoff; at: Conversation }) {
  const [isDone, copy] = useCopy(() => `/handoff ${it.words}`.trim());
  const began = handedOff(it.words);
  return (
    <div className="mew">
      <span className="mact"><button type="button" className="ib sm" data-tip="Copy" aria-label="Copy the message" onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button></span>
      <div className="mec">
        <BeganCard
          it={began} at={at} words={it.words && spelled(began.words)}
          foot={<button type="button" className="syf" title="Go to that session" onClick={() => at.goesTo(it.id)}><span>Goes on in</span><b className="cut">{spelled(it.title)}</b><Ui of="arrow-right" size={14} /></button>}
        />
      </div>
    </div>
  );
}
