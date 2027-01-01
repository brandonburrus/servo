import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect } from "react";
import { areDrawn } from "../model/ask";
import { type Automations as Model, type Draft, type Trial, isChanged, titleOf } from "../model/automations";
import type { Desk } from "../model/desk";
import { flowTitle } from "../model/flows";
import { limitOf, micros, tokens } from "../model/flow-run";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import { ago, clock, coming, moment, sentence, withHours } from "../model/words";
import { ComingRows, ComingText } from "./Coming";
import { Icon, SpaceIcon, Ui } from "./icons";
import { type Fact, Facts, FlowIcon, More, Numbered, Page, TOO_OLD, Used, Wrong, once } from "./OwnPages";
import { MenuItem } from "./RowMenu";
import { Change, Sections } from "./Sections";
import { MARKS } from "./Sidebar";
import type { Mark } from "../model/sidebar";

const ICONS: Record<string, React.ComponentProps<typeof Ui>["of"]> = {
  time: "alarm-clock", git: "git-branch", files: "file", session: "message-circle", github: "git-pull-request", script: "code",
};
const TriggerIcon = ({ of, size }: { of: string | undefined; size: number }) => <Ui of={ICONS[of ?? ""] ?? "alarm-clock"} size={size} />;

const IDEAS: [string, React.ComponentProps<typeof Ui>["of"], Partial<Draft>][] = [
  ["Every weekday at 9, tell me what changed overnight", "alarm-clock", { task: "Tell me what changed overnight" }],
  ["When CI fails on my pull requests, fix it", "git-pull-request", { task: "Find out why CI failed, fix it, and push to the same branch", by: "github", event: "ci_failed", hasWorktree: true }],
  ["When someone asks for my review, read the change first", "eye", { task: "Read the change and tell me what matters in it. Change nothing", by: "github", event: "review_requested" }],
];

const agoOf = (iso: string) => {
  const it = ago(Date.parse(iso));
  return it === "now" ? "just now" : `${it} ago`;
};
const said = (text: string) => spelled(sentence(text));

/** What it did last or does now, and what comes next. */
function lastOf(it: Servo.OwnAutomation): { mark: Mark | null; last: string; next: string } {
  const { running = [], last, next = [] } = it;
  const work = running.find((one) => one.needs_you) ?? running[0];
  if (it.state === "broken") return { mark: "failed", last: said(it.why ?? "Its file can’t be read"), next: "Off until its file is right" };
  if (isChanged(it)) return { mark: "needsYou", last: said(it.why ?? "It changed"), next: "Off until you look at it" };
  if (work?.needs_you) return { mark: "needsYou", last: work.item ? spelled(work.item) : "A question for you", next: `Waits for you, started ${agoOf(work.started_at)}` };
  if (work) return { mark: "working", last: work.item ? `Working on ${spelled(work.item)}` : "Working", next: `Started ${agoOf(work.started_at)}${running.length > 1 ? `, and ${running.length - 1} more` : ""}` };
  const ends = next[0] ? `Next: ${coming(next[0])}` : it.checked_at ? `Checked ${agoOf(it.checked_at)}` : it.check_at ? "Has not checked yet" : "";
  if (it.state !== "on") return { mark: null, last: it.why ? said(it.why) : "Off", next: last ? `Last ran ${when(last.at)}` : "" };
  if (it.trouble) return { mark: "failed", last: said(it.trouble), next: ends };
  if (!last) return { mark: null, last: "Has not run yet", next: ends };
  return { mark: MARK_OF[last.outcome] ?? null, last: last.outcome === "completed" ? `Finished ${when(last.ended_at ?? last.at, true)}` : last.says ? said(last.says) : NAMED[last.outcome] ?? "", next: ends };
}
/** As it stands in a sentence: `at 9:02 AM`, `yesterday`, or `on Dec 26`. */
function when(iso: string, isFull = false): string {
  const it = moment(iso);
  return it === "Yesterday" ? "yesterday" : /M$/.test(it) ? `at ${it}` : isFull ? `on ${it}` : it;
}
const MARK_OF: Record<string, Mark> = { completed: "finished", failed: "failed", stopped: "failed", gave_up: "failed" };
const NAMED: Record<string, string> = { completed: "Finished", failed: "Failed", stopped: "Stopped", gave_up: "Gave up", skipped: "Did not start", ignored: "Nothing to do" };

const Marked = ({ of }: { of: Mark | null }) => <span className="st" title={of ? MARKS[of][1] : undefined}>{of && MARKS[of][0]}</span>;

function OnSwitch({ it, all, isOff = false }: { it: Servo.OwnAutomation; all: Model; isOff?: boolean }) {
  const isOn = it.state === "on";
  return (
    <button type="button" role="switch" className={`sw2 ${isOn ? "on" : ""}`} aria-checked={isOn} aria-label={titleOf(it)} disabled={isOff} onClick={() => void all.set(it.name, !isOn)}><i /></button>
  );
}

export function Automations({ desk, place, name }: { desk: Desk; place: Place; name: string | null }) {
  const all = useStore(desk.automations);
  useEffect(() => all.view(name), [all, name]);
  return name === null ? <List {...{ all, desk, place }} /> : <One key={name} {...{ all, desk, place, name }} />;
}

function List({ all, desk, place }: { all: Model; desk: Desk; place: Place }) {
  if (!all.all) return (
    <Page name="Automations">
      {all.problem ? <Wrong of={all.problem} /> : <ComingRows label="Reading the automations" as="skf" icon={17} end={40} rows={[[190, 250], [150, 220], [230, 180], [170, 240]]} />}
    </Page>
  );
  const { today, day_cost_micros: most, automations } = all.all;
  if (!automations.length) return (
    <Page name="Automations">
      <div className="at-none">
        <span className="at-big"><Ui of="alarm-clock" size={26} /></span>
        <h2>Nothing runs by itself yet</h2>
        <p>An automation starts work at a set time, when something happens on GitHub, or when a script finds something new. Fill one in, or tell Servo what you want and it writes one for you to approve.</p>
        <div className="at-ideas">
          {IDEAS.map(([text, icon, draft]) => (
            <button key={text} type="button" className="choice" onClick={() => all.fills(draft)}>
              <span className="at-ic"><Ui of={icon} size={16} /></span><span style={{ flex: 1 }}>{text}</span><Icon of="CHEV" />
            </button>
          ))}
        </div>
        <button type="button" className="ch go" onClick={() => all.fills({})}>New automation</button>
      </div>
    </Page>
  );
  const day = `${micros(today.cost_micros)} of ${limitOf(most)} spent today`;
  return (
    <Page name="Automations">
      <div className="at-top">
        <div className="at-day"><span>Today</span><b>{micros(today.cost_micros)}</b><span>of {limitOf(most)}</span><Used part={today.cost_micros / Math.max(1, most)} label={day} /></div>
        <span style={{ flex: 1 }} />
        <button type="button" className="ch lt" onClick={() => all.fills({})}>New automation</button>
      </div>
      <Wrong of={all.problem} />
      {all.groups.map((group) => (
        <section key={group.id} aria-label={group.name}>
          <h3 className="ph">{group.name} <span className="sm2" style={{ fontWeight: 400, marginLeft: 4 }}>{group.all.length}</span></h3>
          <div className="hrs">{group.all.map((it) => <Row key={it.name} {...{ it, all, desk, place }} />)}</div>
        </section>
      ))}
    </Page>
  );
}

function Row({ it, all, desk, place }: { it: Servo.OwnAutomation; all: Model; desk: Desk; place: Place }) {
  const { mark, last, next } = lastOf(it);
  const refused = all.refusal(it.name);
  const isQuiet = it.state === "off" && !it.running?.length;
  const open = () => place.toPage({ is: "automations", name: it.name });
  return (
    <div className={`at-row ${isQuiet ? "at-off" : ""}`}>
      <button type="button" className="hop" aria-label={`Open ${titleOf(it)}`} onClick={open} />
      <span className="at-ic"><TriggerIcon of={it.trigger} size={17} /></span>
      <span className="at-nm"><b className="cut" title={titleOf(it)}>{titleOf(it)}</b><small className="cut">{said(withHours(it.when ?? ""))}</small></span>
      <Where root={it.cwd ?? null} desk={desk} />
      <span className={`at-last ${mark === "needsYou" ? "need" : ""}`}>
        <Marked of={mark} />
        <span className="at-nm">
          <span className="cut" title={last}>{refused ? "That did not work" : last}</span>
          <small className="cut" {...(refused ? { role: "alert", title: refused.message, style: { color: "var(--bad)" } } : {})}>{refused ? refused.message : next}</small>
        </span>
      </span>
      <span className="num at-cost" title="Spent today">{it.today.cost_micros > 0 && micros(it.today.cost_micros)}</span>
      {isChanged(it) || it.state === "broken" ? <button type="button" className="ch sml at-look" onClick={open}>Look at it</button> : <OnSwitch it={it} all={all} />}
    </div>
  );
}
export const Where = ({ root, desk }: { root: string | null; desk: Desk }) => {
  const space = root ? desk.space(root) : null;
  return <span className="hw at-ws">{space && <><SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={14} /><span className="cut">{space.name}</span></>}</span>;
};

function One({ all, desk, place, name }: { all: Model; desk: Desk; place: Place; name: string }) {
  const detail = all.detail(name);
  const it = (detail instanceof Problem ? null : detail?.automation) ?? all.find(name);
  if (!it) return (
    <Page name="Automation">{detail instanceof Problem ? <Wrong of={detail} /> : <ComingText label="Reading the automation" />}</Page>
  );
  const known = detail instanceof Problem ? null : detail;
  const isAtWork = !!it.running?.length;
  const isStarting = all.isStarting(name);
  const { state } = it;
  const root = it.cwd ?? place.folder;
  const writes = (text: string) => {
    if (root) place.new(root);
    place.writes(text);
  };
  return (
    <Page name={titleOf(it)}>
      <header className="at-hd">
        <span className="at-ic at-hi"><TriggerIcon of={it.trigger} size={20} /></span>
        <div style={{ flex: 1, minWidth: 0 }}><h2>{titleOf(it)}</h2><p>{said(withHours(it.when ?? ""))}</p></div>
        <button type="button" className="ch" disabled={!it.is_approved || isAtWork || isStarting} onClick={once(() => void all.run(name))}>{isAtWork ? "Running" : "Run now"}</button>
        <OnSwitch it={it} all={all} isOff={state !== "on" && state !== "off"} />
        <More>
          {(close) => {
            const act = (does: () => void) => () => { close(); does(); };
            return (
              <>
                <MenuItem name="Change it with Servo…" icon="pencil" pick={act(() => writes(`Change the automation ${name}: `))} />
                {known && !desk.host.isAway && <MenuItem name="Show its file" icon="file" pick={act(() => void desk.host.edit(known.file))} />}
                <MenuItem name="Copy its name" icon="copy" pick={act(() => { void navigator.clipboard.writeText(name); desk.manage.tell(`Copied ${name}`); })} />
                <span className="sepl" style={{ display: "block" }} />
                <MenuItem name="Delete…" icon="trash" pick={act(() => all.asksToRemove(name))} />
              </>
            );
          }}
        </More>
      </header>
      <Wrong of={all.refusal(name)} />
      {detail instanceof Problem && <Wrong of={detail} />}
      {state === "changed" ? <Changed {...{ it, all, place }} approvedAt={known?.approved_at ?? null} ask={() => writes(`What changed in the automation ${name}, and why?`)} />
      : it.why ? <p className="at-says need">{said(it.why)}</p> : it.trouble && <p className="at-says need">{said(it.trouble)}</p>}
      {known?.has_change && state !== "changed" && (
        <section className="at-warn">
          <b>A change to it waits for you</b><p>The version that you approved goes on until you turn on the new one.</p>
          <div className="askb"><span style={{ flex: 1 }} /><button type="button" className="ch go" onClick={() => all.looksAt(name)}>Look at it</button></div>
        </section>
      )}
      {!known ? !(detail instanceof Problem) && <ComingText label="Reading the automation" /> : <Known {...{ known, all, desk, place }} />}
    </Page>
  );
}

function Changed({ it, all, place, approvedAt, ask }: { it: Servo.OwnAutomation; all: Model; place: Place; approvedAt: string | null; ask: () => void }) {
  const offer = all.offer(it.name);
  const known = offer instanceof Problem ? null : offer;
  const sections = known?.page.sections ?? [];
  const isDifferent = (one: Servo.QuestionSection) => one.title === "What is different";
  const lines = sections.find(isDifferent)?.lines ?? [];
  // What Servo warns of goes with the change, because what may be done with it is as new as it is.
  const warned = sections.filter((one) => !isDifferent(one)).map((one) => ({ ...one, lines: one.lines.filter((it) => it.type === "field" && it.warns) })).filter((one) => one.lines.length);
  const isWhole = areDrawn(sections);
  return (
    <section className="at-warn" aria-label="What changed">
      <b>It changed, so it is off until you look at it</b>
      <p>What you approved{approvedAt ? ` ${when(approvedAt, true)}` : ""} is what runs, and nothing else. Read what is different, then turn it on again.</p>
      {offer instanceof Problem ? <Wrong of={offer} /> : !offer ? <ComingText label="Reading what changed" isCode lines={4} /> : (
        <>
          <Change lines={lines} />
          {warned.length > 0 && <div className="at-sheet"><Sections of={warned} /></div>}
          {!isWhole && <Wrong of={TOO_OLD} />}
          {(offer.new_hosts ?? []).map((host) => (
            <p key={host} className="at-new"><Ui of="globe" size={15} color="var(--need)" /><span>New: the script can now reach <b>{spelled(host)}</b></span></p>
          ))}
        </>
      )}
      <div className="askb">
        <button type="button" className="ch" onClick={() => place.toPage({ is: "automations" })}>Leave it off</button>
        <span style={{ flex: 1 }} />
        {known && <button type="button" className="ch" onClick={() => all.looksAt(it.name)}>Show all of it</button>}
        <button type="button" className="ch" onClick={ask}>Ask Servo why</button>
        <button type="button" className="ch go" disabled={!known || !isWhole} onClick={once(() => void all.turnOn(it.name))}>Turn on again</button>
      </div>
    </section>
  );
}

/** What one run may use, before its time. */
const mostOf = ({ cost_micros: cost, tokens: count }: Servo.AutomationLimits) => (cost != null ? `${limitOf(cost)} and ` : count != null ? `${tokens(count)} and ` : "");

/** What Servo says of it in its own sections, as the facts beside it. */
const factsIn = ({ title, lines }: Servo.QuestionSection) => ({
  title: title || "Look at this",
  all: lines.flatMap((it): Fact[] => it.type === "field" ? [{ name: sentence(it.name), value: sentence(title === "When" ? withHours(it.value) : it.value), ...(it.warns ? { as: "need" as const } : {}) }] : []),
});

function Known({ known, all, desk, place }: { known: Servo.AutomationDetail; all: Model; desk: Desk; place: Place }) {
  const { automation: it, limits, scripts = [], inputs = {}, task, runs = [], facts = [] } = known;
  const passed = runs.filter((one) => one.outcome === "ignored");
  const shown = runs.filter((one) => one.outcome !== "ignored");
  const { today } = it;
  const flow = it.workflow;
  return (
    <div className="at-two">
      <div className="at-left">
        {task && <section aria-label="Task"><h3 className="ph">Task</h3><div className="card2 at-task">{spelled(task)}</div></section>}
        {flow && (
          <section aria-label="Starts a workflow">
            <h3 className="ph">Starts a workflow</h3>
            <button type="button" className="card2 at-flow" onClick={() => place.toPage({ is: "workflows", name: flow, ...(it.cwd ? { cwd: it.cwd } : {}) })}>
              <FlowIcon size={17} /><b>{flowTitle(flow)}</b><span style={{ flex: 1 }} /><Icon of="CHEV" />
            </button>
            {Object.keys(inputs).length > 0 && <div className="card2 at-inputs">{Object.entries(inputs).map(([name, value]) => <div key={name} className="at-fact"><span>{spelled(name)}</span><span>{spelled(value)}</span></div>)}</div>}
          </section>
        )}
        {scripts.map((script, n) => (
          <section key={script.file} aria-label="Script">
            <h3 className="ph at-sh">
              <span>Script</span><span className="sm2">{spelled(script.file)}</span><span style={{ flex: 1 }} />
              {n === 0 && it.is_approved && !isChanged(it) && <button type="button" className="ch lt" disabled={all.trial(it.name)?.isBusy} onClick={once(() => void all.tries(it.name))}>{all.trial(it.name) ? "Test again" : "Test it"}</button>}
            </h3>
            <Numbered text={script.text} language={script.language} />
            {n === 0 && <Tried of={all.trial(it.name)} />}
          </section>
        ))}
        <section aria-label="Runs">
          <h3 className="ph">Runs</h3>
          {(it.running ?? []).length + shown.length === 0 ? <p className="at-over">It has not run yet.</p> : (
            <div className="hrs">
              {(it.running ?? []).map((run, n) => {
                const line = run.session ? desk.item(run.session)?.line : null;
                return <Run key={`now ${n}`} mark={run.needs_you ? "needsYou" : "working"} title={run.item ?? moment(run.started_at)} says={line ?? (run.needs_you ? "Waits for your answer" : `Working for ${clock((Date.now() - Date.parse(run.started_at)) / 1000)}`)} cost="" at="Now" {...(run.session ? { open: () => place.open(run.session!) } : {})} />;
              })}
              {shown.map((run, n) => (
                <Run
                  key={`${run.at} ${n}`} mark={MARK_OF[run.outcome] ?? null} title={run.item ?? new Date(run.at).toLocaleDateString("en-US", { weekday: "long", month: "short", day: "numeric" })}
                  says={run.says ?? NAMED[run.outcome] ?? ""} cost={run.cost_micros ? micros(run.cost_micros) : ""} at={moment(run.ended_at ?? run.at)}
                  {...(run.session && desk.row(run.session) ? { open: () => place.open(run.session!) } : {})}
                />
              ))}
            </div>
          )}
          {passed.length > 0 && <p className="at-over">Passed over {passed.length === 1 ? "one time" : `${passed.length} times`}. The last: {said(passed[0]!.says ?? passed[0]!.item ?? "Nothing to do")}</p>}
        </section>
      </div>
      <aside className="at-right">
        {facts.map((one, n) => <Facts key={n} {...factsIn(one)} />)}
        {limits && (
          <Facts title="Limits" all={[
            ...(limits.day_cost_micros != null ? [{ name: "Today", value: `${micros(today.cost_micros)} of ${limitOf(limits.day_cost_micros)}`, used: { part: today.cost_micros / Math.max(1, limits.day_cost_micros), label: "Spent today" } }]
            : limits.day_tokens != null ? [{ name: "Today", value: `${tokens(today.tokens)} of ${tokens(limits.day_tokens)}`, used: { part: today.tokens / Math.max(1, limits.day_tokens), label: "Used today" } }] : []),
            { name: "Runs today", value: `${today.runs} of ${limits.day_runs}`, used: { part: today.runs / Math.max(1, limits.day_runs), label: "Runs today" } },
            { name: "One run", value: `At most ${mostOf(limits)}${clock(limits.time_ms / 1000).replace(/ 00[sm]$/, "")}` },
          ]} />
        )}
        <Facts title="File" all={[{ name: "Name", value: known.file.split("/").at(-1)!, as: "name" }, ...(known.approved_at ? [{ name: "Approved", value: moment(known.approved_at) }] : [])]} />
      </aside>
    </div>
  );
}

function Run({ mark, title, says, cost, at, open }: { mark: Mark | null; title: string; says: string; cost: string; at: string; open?: () => void }): ReactNode {
  return (
    <div className="at-run">
      {open && <button type="button" className="hop" aria-label={`Open ${spelled(title)}`} onClick={open} />}
      <Marked of={mark} />
      <span className="at-nm"><span className="cut">{spelled(title)}</span><small className={`cut ${mark === "needsYou" ? "need" : ""}`} title={says}>{said(says)}</small></span>
      <span className="num">{cost}</span><span className="num" style={{ width: 74 }}>{at}</span>
    </div>
  );
}

function Tried({ of }: { of: Trial | null }) {
  if (!of) return null;
  const { trial, problem } = of;
  if (problem) return <Wrong of={problem} />;
  if (!trial) return <ComingRows label="Testing the script" as="skf" rows={[180, 240]} />;
  const { found, problems = [] } = trial;
  const fresh = found.filter((it) => it.is_new).length;
  return (
    <div className="card2 at-found up1" role="status">
      <div className="srow">
        <span className="st"><Icon of="CHECK" /></span>
        <span style={{ flex: 1 }}><b>{found.length ? `Found ${found.length} ${found.length === 1 ? "item" : "items"}, ${fresh} ${fresh === 1 ? "is" : "are"} new` : "Found nothing"}</b>
          <span className="ds">{trial.is_first ? "It has not looked before. What it finds first is taken as seen, and starts nothing" : "A test starts nothing and marks nothing as seen"}</span></span>
      </div>
      {found.map((it, n) => <div key={n} className="srow" style={it.is_new ? {} : { color: "var(--dim)" }}><span style={{ flex: 1 }}>{spelled(it.title)}</span>{it.is_new ? <span className="at-tag">New</span> : <span className="sm2">Seen</span>}</div>)}
      {problems.map((it, n) => <div key={`p${n}`} className="srow"><Wrong of={said(it)} /></div>)}
    </div>
  );
}
