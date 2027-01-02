import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { colored, inked } from "../model/colors";
import type { Desk } from "../model/desk";
import { languageOf } from "../model/diff";
import { SIZES, planOf } from "../model/flow-drawing";
import { limitOf, micros } from "../model/flow-run";
import type { Place } from "../model/place";
import { type Reflection as Model, type SuggestionId, dayOfSeconds, kindOf, longAgo, onDay, quotesOf, sinceOf, suggestionTitle, whyOf } from "../model/reflection";
import { spelled } from "../model/seen";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import { sentence } from "../model/words";
import { Where } from "./Automations";
import { ComingRows, ComingText } from "./Coming";
import { Dialog } from "./Dialog";
import { FlowDiagram } from "./FlowDiagram";
import { Icon, Ui } from "./icons";
import { modelName, useOffers } from "./models";
import { Choice, Flip, Row } from "./NewAutomation";
import { type Fact, Facts, FlowIcon, Numbered, Page, Used, Wrong, once } from "./OwnPages";
import { useMenuKeys } from "./RowMenu";
import { Segments } from "./Segments";
import { Step } from "./Workflows";
import { isCommand } from "../model/system";

const ICONS: Record<string, React.ComponentProps<typeof Ui>["of"]> = {
  instructions: "file", old_instructions: "file", permission: "shield-check", hook: "webhook", agent: "bot", skill: "scroll-text", outside: "cable",
};
const KindMark = ({ of, size }: { of: Servo.Suggested; size: number }) =>
  of.kind === "workflow" ? <FlowIcon size={size} /> : <span className="at-ic"><Ui of={ICONS[of.kind] ?? "sprout"} size={size} /></span>;

export function Reflection({ desk, place, one }: { desk: Desk; place: Place; one: SuggestionId | null }) {
  const all = useStore(desk.reflection);
  const { isFront } = useStore(desk.notices);
  useEffect(() => {
    if (isFront) void all.read();
  }, [all, isFront]);
  return (
    <>
      {one ? <One key={`${one.cwd} ${one.id}`} {...{ all, desk, place, of: one }} /> : <List {...{ all, desk, place }} />}
      {all.isSettingUp && <SetUp all={all} desk={desk} />}
    </>
  );
}

function List({ all, desk, place }: { all: Model; desk: Desk; place: Place }) {
  const { report, settings, waiting, accepted } = all;
  if (!report || !settings) return (
    <Page name="Reflection">
      {all.problem ? <Wrong of={all.problem} /> : <ComingRows label="Reading what Servo learned" as="skf" icon={17} end={40} rows={[[190, 110], [230, 150], [160, 120]]} />}
    </Page>
  );
  const { memories = [], read = [], later = 0 } = report;
  const isEmpty = !waiting.length && !accepted.length && !memories.length && !read.length;
  if (!settings.auto && isEmpty) return <Page name="Reflection"><Wrong of={all.problem} /><Off all={all} most={settings.day_micros} /></Page>;
  const branches = new Set<string>();
  return (
    <Page name="Reflection">
      <div className="at-top">
        {settings.auto ? (
          <div className="at-day">
            <span>Today</span><b>{micros(report.spent_micros)}</b><span>of {limitOf(settings.day_micros)}</span>
            <Used part={report.spent_micros / Math.max(1, settings.day_micros)} label={`${micros(report.spent_micros)} of ${limitOf(settings.day_micros)} spent today`} />
          </div>
        ) : <p className="at-lead">Servo does not read your finished sessions now.</p>}
        <span style={{ flex: 1 }} />
        {!settings.auto && <button type="button" className="ch go" onClick={() => void all.set("auto", true)}>Turn on</button>}
        <button type="button" className="ch lt" onClick={() => all.setsUp(true)}>Set up</button>
      </div>
      <Wrong of={all.problem} />
      <section aria-label="To decide">
        <h3 className="ph">To decide {waiting.length > 0 && <span className="sm2" style={{ marginLeft: 4 }}>{waiting.length}</span>}</h3>
        {!waiting.length && <p className="rf-none">{settings.auto ? "Nothing waits for you. Servo goes on reading the sessions you finish." : "Nothing waits for you."}</p>}
        <div className="hrs">
          {waiting.map((it) => (
            <div key={`${it.cwd} ${it.id}`} className="at-row rf-row">
              <button type="button" className="hop" aria-label={`Look at ${suggestionTitle(it)}`} onClick={() => place.toPage({ is: "reflection", one: { cwd: it.cwd, id: it.id } })} />
              <KindMark of={it} size={17} />
              <span className="at-nm"><b className="cut" title={suggestionTitle(it)}>{suggestionTitle(it)}</b><small className="cut">{kindOf(it)}</small></span>
              <Where root={it.cwd} desk={desk} />
              <span className="rf-why cut" title={whyOf(it)}>{whyOf(it)}</span><span className="num">{dayOfSeconds(it.at)}</span><span className="rf-go"><Icon of="CHEV" /></span>
            </div>
          ))}
        </div>
        {later > 0 && <p className="rf-none">{later} more {later === 1 ? "follows" : "follow"} once you decided on these.</p>}
      </section>
      {accepted.length > 0 && (
        <section aria-label="Accepted">
          <h3 className="ph">Accepted</h3>
          <div className="hrs">
            {accepted.map((it) => {
              const branch = it.made?.branch ?? null;
              const isFirst = !!branch && !branches.has(`${it.cwd} ${branch}`);
              if (branch) branches.add(`${it.cwd} ${branch}`);
              return <Accepted key={`${it.cwd} ${it.id}`} {...{ it, all, desk, isFirst }} />;
            })}
          </div>
        </section>
      )}
      {memories.length > 0 && (
        <section aria-label="Changed in your memory">
          <h3 className="ph at-sh"><span>Changed in your memory</span><span style={{ flex: 1 }} /><button type="button" className="tx rf-all" onClick={() => place.toPage({ is: "memory" })}>All memories</button></h3>
          <div className="hrs">{memories.map((it) => <Learned key={`${it.cwd} ${it.name}`} {...{ it, all, desk }} />)}</div>
        </section>
      )}
      {read.length > 0 && <Read all={read} desk={desk} />}
    </Page>
  );
}

const Off = ({ all, most }: { all: Model; most: number }) => (
  <div className="at-none">
    <span className="at-big"><Ui of="sprout" size={26} /></span>
    <h2>Servo can learn from your sessions</h2>
    <p>Once a session is over, Servo reads it and looks for what would have made it go better: a line for AGENTS.md, a permission, a workflow for something you did by hand. It saves memories by itself. Everything else waits here for your yes.</p>
    <button type="button" className="ch go" onClick={() => void all.set("auto", true)}>Turn on</button>
    <p className="rf-fine">At most {limitOf(most)} a day. A session goes only to the provider it ran on. <button type="button" className="tx" onClick={() => all.setsUp(true)}>Change this</button></p>
  </div>
);

function Accepted({ it, all, desk, isFirst }: { it: Servo.Suggested; all: Model; desk: Desk; isFirst: boolean }) {
  const { branch, pull } = it.made ?? {};
  const since = sinceOf(it);
  return (
    <div className="at-row rf-row still">
      <span className="rf-ok"><Icon of="CHECK" /></span>
      <span className="at-nm"><b className="cut" title={suggestionTitle(it)}>{suggestionTitle(it)}</b><small className="cut">{kindOf(it)}</small></span>
      <Where root={it.cwd} desk={desk} />
      <span className={`rf-why rf-st ${since?.isBad ? "need" : ""}`}>
        {since && <span className="cut" title={since.says}>{since.says}</span>}
        {pull && <button type="button" className="tx rf-pr" title="Open the pull request" onClick={() => desk.host.openLink(pull.url)}><Ui of="git-pull-request" size={15} color="var(--ok)" /><span>#{pull.number}</span></button>}
        {branch && <span className="cut rf-br" title={branch}>{spelled(branch)}</span>}
        {branch && !pull && isFirst && (all.isMaking(branch)
          ? <span className="st" role="status" aria-label="Creating the pull request"><Icon of="SPIN" /></span>
          : <button type="button" className="ch sml lt" onClick={once(() => void all.pull(it.cwd, branch))}>Create PR</button>)}
      </span>
      <span className="num rf-end">{dayOfSeconds(it.decided_at ?? it.at)}</span>
    </div>
  );
}

const DID: Record<string, string> = { added: "Added", corrected: "Corrected", removed: "Removed" };
function Learned({ it, all, desk }: { it: Servo.LearnedMemory; all: Model; desk: Desk }) {
  const from = desk.row(it.session);
  return (
    <div className="at-row rf-row still">
      <span className="at-ic rf-dim"><Ui of="brain" size={17} /></span>
      <span className="at-nm"><b className="cut" title={it.about}>{spelled(it.about)}</b><small className="cut">{DID[it.did] ?? "Changed"}{from?.title ? `, from “${spelled(from.title)}”` : ""}</small></span>
      <Where root={it.cwd} desk={desk} />
      <span><button type="button" className="ch sml lt" aria-label={`Undo the change to ${it.about}`} onClick={once(() => void desk.memories.undo(it).then(() => all.read()))}>Undo</button></span>
      <span className="num rf-end">{dayOfSeconds(it.at)}</span>
    </div>
  );
}

const many = (n: number, one: string, all: string) => `${n} ${n === 1 ? one : all}`;
/** The sessions that Servo read, behind a line that says how many they were. */
function Read({ all, desk }: { all: Servo.SessionRead[]; desk: Desk }) {
  const [isOpen, setOpen] = useState(false);
  const isToday = (at: number) => new Date(at * 1000).toDateString() === new Date().toDateString();
  const today = all.filter((it) => isToday(it.at)).length;
  const when = longAgo(all[0]!.at);
  return (
    <section className="rf-rd" aria-label="Sessions that Servo read">
      <button type="button" className="tx rf-rb" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>
        <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span>
        {today ? `Read ${many(today, "session", "sessions")} today, the last one ${when}` : `Read no session today, the last one ${when}`}
      </button>
      <div className={`grow ${isOpen ? "on" : ""}`}>
        <div>
          {all.map((it, n) => {
            const made = [it.suggestions && many(it.suggestions, "suggestion", "suggestions"), it.memories && many(it.memories, "memory", "memories")].filter(Boolean);
            return (
              <div key={n} className="rf-rr">
                <span className="cut">{spelled(desk.row(it.session)?.title ?? "A session")}</span><Where root={it.cwd} desk={desk} />
                <span className="cut">{made.length ? made.join(", ") : "Nothing to learn"}</span><span className="num">{it.cost_micros != null && micros(it.cost_micros)}</span>
              </div>
            );
          })}
        </div>
      </div>
    </section>
  );
}

// One suggestion

/** The name of its button says all that the button does. */
function saysOf(to: Servo.SuggestionPlace, makesPull: boolean, open: string | null | undefined) {
  return to === "open_files" ? (open ? `Accept on ${spelled(open)}` : "Accept") : makesPull ? "Accept and create PR" : to === "last_branch" ? "Accept in your last branch" : "Accept in a new branch";
}

/** The lines of a change, all of them. Nothing of it is behind a scroll bar of its own. */
function Changed({ edit }: { edit: Servo.SuggestionEdit }) {
  const { diff, path } = edit;
  const language = languageOf(path);
  const hunks = useMemo(() => {
    if (diff.kind !== "hunks") return null;
    return diff.hunks.map((hunk) => {
      let [before, after] = [hunk.before, hunk.after];
      return hunk.lines.map((it) => {
        const n = it.side === "before" ? before : after;
        if (it.side !== "after") before += 1;
        if (it.side !== "before") after += 1;
        return { n, side: it.side, parts: colored(it.text, language)[0] ?? [] };
      });
    });
  }, [diff, language]);
  if (!hunks) return <Wrong of={CANT} />;
  return (
    <div className="paper at-code" tabIndex={0}>
      {hunks.map((lines, part) => (
        <div key={part} className={part ? "rf-hunk" : ""}>
          {lines.map(({ n, side, parts }, at) => (
            <div key={at} className={`ln wrap ${side === "after" ? "a" : side === "before" ? "d" : ""}`}>
              <span className="n">{n}</span><span className="k">{side === "after" ? "+" : side === "before" ? "−" : ""}</span>
              <span style={{ whiteSpace: "pre-wrap" }}>{parts.map((it, n) => <span key={n} style={inked(it.color)}>{spelled(it.text)}</span>)}{!parts.length && " "}</span>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}
const CANT = "This change can’t be shown here. Decide on it with /reflect in a terminal.";

/** What is so new that it has nothing to compare it with reads as a file. */
const isWhole = (edit: Servo.SuggestionEdit, text: string | null | undefined) => !!edit.is_new && !!text?.includes("\n");

function One({ all, desk, place, of }: { all: Model; desk: Desk; place: Place; of: SuggestionId }) {
  const [view, setView] = useState<"Steps" | "File">("Steps");
  const [draft, setDraft] = useState<string | null>(null);
  const [isKeeping, setKeeping] = useState(false);
  /** The change whose end was on the screen. Another one has to be read again. */
  const [read, setRead] = useState<string | null>(null);
  useEffect(() => void all.readOne(of), [all, of.cwd, of.id]);
  const detail = all.detail(of);
  const known = detail instanceof Problem ? null : detail;
  const it = known?.suggestion ?? all.find(of);
  const offers = useOffers(desk);
  const end = useRef<HTMLElement>(null);
  const seen = known?.seen;
  useEffect(() => {
    const at = end.current;
    if (!at || !seen || draft !== null) return;
    const sees = new IntersectionObserver((all) => all.some((one) => one.isIntersecting) && setRead(seen));
    sees.observe(at);
    return () => sees.disconnect();
  }, [seen, draft, view]);
  const parts = useMemo(() => planOf(known?.plan ?? []), [known]);
  if (!it) return <Page name="Suggestion">{detail instanceof Problem ? <Wrong of={detail} /> : <ComingText label="Reading the suggestion" />}</Page>;

  const title = suggestionTitle(it);
  const waits = it.state === "waits";
  const hasRead = !!known && read === known.seen;
  const edits = known?.edits ?? [];
  const canShow = !known || edits.every((one) => one.diff.kind === "hunks" || isWhole(one, known.text));
  const isLocked = !hasRead || draft !== null || !canShow || !!known?.cannot;
  const back = () => place.toPage({ is: "reflection" });
  const keep = async () => {
    if (!known || draft === null || isKeeping) return;
    setKeeping(true);
    const isDone = await all.edit(known, draft);
    setKeeping(false);
    if (isDone) setDraft(null);
  };
  const editor = draft !== null && (
    <>
      <textarea
        className="well garea rf-ed" rows={draft.includes("\n") ? 18 : 3} aria-label="The new text" autoFocus value={draft} onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter" && isCommand(event)) void keep();
          if (event.key !== "Escape") return;
          event.stopPropagation();
          setDraft(null);
        }}
      />
      <div className="askb" style={{ marginTop: 12 }}>
        <span style={{ flex: 1 }} /><button type="button" className="ch sml lt" onClick={() => setDraft(null)}>Cancel</button>
        <button type="button" className="ch sml" disabled={!draft.trim() || draft === known?.text || isKeeping} onClick={() => void keep()}>Use this text</button>
      </div>
    </>
  );
  const files = known && edits.map((edit, n) => (
    <section key={edit.path} aria-label={edit.path}>
      <h3 className="ph at-sh"><span className="cut">{spelled(edit.path)}</span><span style={{ flex: 1 }} />{waits && n === 0 && known.text != null && draft === null && <button type="button" className="ch lt sml" onClick={() => setDraft(known.text!)}>Edit</button>}</h3>
      {n === 0 && editor ? editor : isWhole(edit, known.text) ? <Numbered text={known.text!} language="markdown" isWrapped /> : <Changed edit={edit} />}
    </section>
  ));
  const isFlow = parts.length > 0;
  return (
    <div className="in hall rf-page" role="region" aria-label={title}>
      <div className="rf-top">
        <header className="at-hd">
          <span className="at-hi" style={{ display: "flex", color: it.kind === "workflow" ? "var(--flow)" : "var(--accent)" }}><KindMark of={it} size={20} /></span>
          <div style={{ flex: 1, minWidth: 0 }}><h2 className="cut" title={title}>{title}</h2><p className="cut">{kindOf(it)} for {spelled(desk.nameOf(it.cwd))}</p></div>
          {waits && known && (
            <>
              {!hasRead && !known.cannot && canShow && <span className="rf-hint">Scroll to the end to accept</span>}
              <button type="button" className="ch lt" onClick={once(() => { back(); void all.decline(it); })}>Decline</button>
              <button type="button" className="ch" onClick={once(() => void place.reviews(it))}>Review with Servo</button>
              <Accept {...{ all, detail: known, isLocked }} tip={draft !== null ? "Use the text first" : known.cannot || !canShow ? "It can’t be accepted here" : "Scroll to the end first"} accept={() => { back(); void all.accept(known); }} />
            </>
          )}
          {!waits && <span className="at-says">{it.state === "accepted" ? "You accepted it" : "You declined it"} {it.decided_at ? dayOfSeconds(it.decided_at) : ""}</span>}
        </header>
      </div>
      <div className="scroll rf-sc">
        <div className="hin at-in">
          {it.about && it.about !== it.title && <p className="rf-does">{spelled(sentence(it.about)).replace(/[.]$/u, "")}.</p>}
          {detail instanceof Problem ? <Wrong of={detail} /> : !known ? <ComingText label="Reading the suggestion" /> : (
            <>
              <Wrong of={known.cannot && spelled(sentence(known.cannot))} />
              {(known.notes ?? []).map((note) => <p key={note} className="at-says">{spelled(sentence(note))}</p>)}
              {isFlow && <div className="fl-pane"><FlowDiagram parts={parts} sizes={SIZES.page} /></div>}
              <div className="at-two">
                <div className="at-left">
                  {isFlow && (
                    <Segments label="Show" style={{ alignSelf: "flex-start", marginBottom: -8 }}>
                      {(["Steps", "File"] as const).map((name) => <button key={name} type="button" className={`sg ${view === name ? "on" : ""}`} aria-pressed={view === name} disabled={draft !== null} onClick={() => setView(name)}>{name}</button>)}
                    </Segments>
                  )}
                  {isFlow && view === "Steps" ? <div className="fl-steps">{known.plan!.map((step, n) => <Step key={n} it={step} />)}</div> : files}
                  <i ref={end} aria-hidden style={{ height: 1, marginTop: -25 }} />
                </div>
                <aside className="at-right">
                  {(known.evidence ?? []).map((one, n) => <Said key={n} one={one} isLast={n === known.evidence!.length - 1} {...{ it, desk, place }} />)}
                  {waits && <Facts title="If you accept" all={then(known, all.placeOf(known))} />}
                  <Facts title="Where it comes from" all={[...(known.model ? [{ name: "Written by", value: modelName(offers, known.model) }] : []), { name: "Made", value: dayOfSeconds(it.at) }]} />
                </aside>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

/** What happens once it is accepted. */
function then({ edits = [], places, limits, suggestion: { kind }, plan }: Servo.SuggestionDetail, to: Servo.SuggestionPlace): Fact[] {
  const all = edits.map((it): Fact => ({ name: it.is_new ? "New file" : "Changes", value: it.path, as: "name" }));
  if (kind === "outside") return [...all, { name: "Before that", value: "Servo asks you once more, with the exact change" }, { name: "Branch", value: "None. It is outside your project" }];
  if (!places || to === "open_files") all.push({ name: "Works", value: "From your next session" });
  else all.push({ name: "Branch", value: to === "last_branch" ? places.last! : places.branch, as: "name" }, { name: "Your files", value: "Stay as they are" }, { name: "Works", value: "Once the branch is merged" });
  if (plan?.length) all.push({ name: "Starts", value: "Only when you start it, or say yes" });
  if (limits) all.push({ name: "One run", value: sentence(limits) });
  return all;
}

/** How much of what was said shows before the rest is asked for. */
const FIRST = 3;
function Said({ one, it, desk, place, isLast }: { one: Servo.SuggestionEvidence; it: Servo.Suggested; desk: Desk; place: Place; isLast: boolean }) {
  const [isAll, setAll] = useState(false);
  const { quotes = [], commands = [] } = one;
  const said = quotesOf(quotes);
  const shown = isAll ? said : said.slice(0, FIRST);
  const from = isLast && it.session ? desk.row(it.session) : undefined;
  const count = quotes.length > 1 ? [`${quotes.length} messages`, one.at && onDay(one.at)].filter(Boolean).join(" ") : one.at ? dayOfSeconds(one.at) : "";
  return (
    <section aria-label={one.title}>
      <h3 className="ph at-sh"><span>{spelled(sentence(one.title))}</span><span style={{ flex: 1 }} /><span className="sm2">{count}</span></h3>
      <div className="card2 rf-said">
        {one.note && <p>{spelled(sentence(one.note))}</p>}
        {shown.map(({ text, times }) => <p key={text}>“{spelled(text)}”{times > 1 && <> <span className="sm2">{times} times</span></>}</p>)}
        {commands.map((line, n) => <p key={n}><code>{spelled(line)}</code></p>)}
        {(from || said.length > FIRST) && (
          <div className="rf-sf">
            {from && <button type="button" className="tx" title="Open the session" onClick={() => place.open(it.session!)}><span className="cut">{spelled(from.title ?? "The session")}</span><Icon of="CHEV" /></button>}
            <span style={{ flex: 1 }} />
            {said.length > FIRST && <button type="button" className="tx" aria-expanded={isAll} onClick={() => setAll(!isAll)}>{isAll ? "Show fewer" : `Show all ${quotes.length}`}</button>}
          </div>
        )}
      </div>
    </section>
  );
}

/** Accepts it, and says and changes where it goes. */
function Accept({ all, detail, isLocked, tip, accept }: { all: Model; detail: Servo.SuggestionDetail; isLocked: boolean; tip: string; accept: () => void }) {
  const [isOpen, setOpen] = useState(false);
  const keys = useMenuKeys<HTMLSpanElement>(isOpen);
  const { places } = detail;
  const title = isLocked ? tip : undefined;
  if (!places) return <span className="rf-acc" title={title}><button type="button" className="ch go" disabled={isLocked} onClick={once(accept)}>Accept</button></span>;
  const [to, makes] = [all.placeOf(detail), all.makesPull(detail)];
  const offers: [Servo.SuggestionPlace, string, string, boolean][] = [
    ["new_branch", "A new branch", places.branch, true],
    ...(places.last ? [["last_branch", "Your last branch", places.last, true] as [Servo.SuggestionPlace, string, string, boolean]] : []),
    ["open_files", "Your open files", places.open ? `On ${places.open}, without a commit` : "Without a commit", false],
  ];
  const canPull = !!places.can_pull && to !== "open_files";
  return (
    <span className="rf-acc rf-two">
      <span title={title} style={{ display: "flex" }}><button type="button" className="ch go" disabled={isLocked} onClick={once(accept)}>{saysOf(to, makes, places.open)}</button></span>
      <button type="button" className="ch go" aria-label="Where the change goes" title="Where the change goes" aria-haspopup="menu" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}><Icon of="DOWN" /></button>
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={() => setOpen(false)} />}
      <span {...keys} className={`glass pop tr rf-to ${isOpen ? "on" : ""}`} role="group" aria-label="Where the change goes" inert={!isOpen}>
        {offers.map(([id, name, note, isName]) => (
          <button key={id} type="button" className="opt" role="radio" aria-checked={to === id} onClick={() => all.goesTo(id)}>
            <span className="rf-tk">{to === id && <Icon of="TICK" />}</span>
            <span className="at-nm"><b>{name}</b><small className={`cut ${isName ? "mk2" : ""}`} title={note}>{spelled(note)}</small></span>
          </button>
        ))}
        <span className="sepl" style={{ display: "block" }} />
        <span className="rf-al">
          <span className="at-nm"><b>Create PR right away</b><small>{places.can_pull ? "Servo pushes it and writes the text" : "This project has no repository on GitHub"}</small></span>
          <button type="button" role="switch" className={`sw2 ${makes ? "on" : ""}`} aria-checked={makes} aria-label="Create PR right away" disabled={!canPull} onClick={() => all.flipPulls()}><i /></button>
        </span>
      </span>
    </span>
  );
}

// Set up

const OFTEN: [number, string][] = [[15, "Every 15 minutes"], [30, "Every 30 minutes"], [120, "Every 2 hours"]];
const REST: [number, string][] = [[1, "1 hour"], [3, "3 hours"], [24, "1 day"]];
const MOST: [number, string][] = [[0.5, "$0.50"], [1, "$1"], [3, "$3"]];
/** The choices, with what is set now when it is none of them. */
const withNow = (all: [number, string][], now: number, name: (now: number) => string) =>
  (all.some(([it]) => it === now) ? all : [...all, [now, name(now)] as [number, string]].sort((a, b) => a[0] - b[0])).map(([it, name]) => [String(it), name] as const);

function SetUp({ all, desk }: { all: Model; desk: Desk }) {
  const { settings } = all;
  const offers = useOffers(desk);
  const close = () => all.setsUp(false);
  if (!settings) return null;
  const models = (offers?.providers ?? []).flatMap((it) => it.models.filter((one) => !one.unusable).map((one) => [`${it.name}/${one.id}`, one.display_name ?? one.id] as const));
  const own = settings.model ?? "";
  const row = (name: string, help: string, choice: ReactNode) => <Row name={name} help={help}>{choice}</Row>;
  return (
    <Dialog title="Set up reflection" width={560} close={close}>
      <div className="card2">
        {row("Learn from finished sessions", "In every project you trust", <Flip name="Learn from finished sessions" isOn={settings.auto} flip={() => void all.set("auto", !settings.auto)} />)}
        {row("How often it looks", "While Servo is open", <Choice label="How often it looks" value={String(settings.every_minutes)} of={withNow(OFTEN, settings.every_minutes, (n) => `Every ${n} minutes`)} pick={(it) => void all.set("every_minutes", Number(it))} />)}
        {row("Reads a session after", "How long nothing happened in it", <Choice label="Reads a session after" value={String(settings.idle_hours)} of={withNow(REST, settings.idle_hours, (n) => `${n} hours`)} pick={(it) => void all.set("idle_hours", Number(it))} />)}
        {row("Most it costs a day", "For all projects together", <Choice label="Most it costs a day" value={String(settings.day_micros / 1e6)} of={withNow(MOST, settings.day_micros / 1e6, (n) => limitOf(n * 1e6))} pick={(it) => void all.set("day_cost", Number(it))} />)}
        {row("Model", "Automatic is a small one of the provider a session ran on", (
          <Choice label="Model" value={own} of={[["", "Automatic"], ...(own && !models.some(([id]) => id === own) ? [[own, modelName(offers, own)] as const] : []), ...models]} pick={(it) => void all.set("model", it || null)} />
        ))}
      </div>
    </Dialog>
  );
}
