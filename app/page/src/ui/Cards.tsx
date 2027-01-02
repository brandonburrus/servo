import type * as Servo from "servo-protocol";
import { type CSSProperties, Fragment, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { type Ask, type Question, type Rule, covers, isLong, lead, lookName, partsOf, takesReason } from "../model/ask";
import { colored, inked } from "../model/colors";
import type { Conversation } from "../model/conversation";
import { SIZES, commandsOf, linesOf } from "../model/flow-drawing";
import { type Range, short, spelled } from "../model/seen";
import { type Steps, chosenIn, isWritten, previewOf, saidIn, wordsIn } from "../model/steps";
import { capital, lined, noted, sentence } from "../model/words";
import { FlowDiagram } from "./FlowDiagram";
import { Icon, Ui } from "./icons";
import { Pane } from "./Parts";
import { Label, Line, Rich } from "./Rich";
import { QuestionLines } from "./QuestionLines";
import { Sections } from "./Sections";

/** The second press of a double click belongs to the card that is gone. */
const once = (act: () => void) => (event: React.MouseEvent) => {
  if (event.detail <= 1) act();
};

const Shell = ({ name, title, hint, why, count, write, skip, later, over, children }: {
  name: string; title: ReactNode; hint?: string | undefined; why: string[]; count?: number; skip?: (() => void) | undefined; children: ReactNode;
  /** Gives the place back to the message field, with the card as one line over it. */
  write?: (() => void) | undefined;
  /** Closes a question that goes on waiting. */
  later?: (() => void) | undefined;
  /** What stands above the title, when it is several questions. */
  over?: ReactNode;
}) => (
  <section
    className="glass ask" aria-label={name} tabIndex={-1}
    style={{ margin: "0 0 8px", boxSizing: "border-box", borderRadius: 24, padding: "16px 16px 14px", display: "flex", flexDirection: "column", gap: 12 }}
  >
    <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
      <div className="qtop">
        {over ?? (title && <h2>{title}</h2>)}
        <span>
          {(count ?? 1) > 1 && <span style={{ padding: "0 8px", lineHeight: "28px" }}>1 of {count}</span>}
          {write && <button type="button" className="tx" title="Write a message first, and answer after it" onClick={once(write)}>Write a message</button>}
          {later && <button type="button" className="tx" title="Close it, and answer later" onClick={once(later)}>Later</button>}
          {skip && <button type="button" className="tx" title="Tell the model that you don't answer  ⎋" onClick={once(skip)}>{over ? "Skip all" : "Skip"}</button>}
        </span>
      </div>
      {over && title && <h2>{title}</h2>}
      {hint && <p className="qhint">{hint}</p>}
      {why.length > 0 && (
        <span style={{ fontSize: 13, lineHeight: "19px", color: "var(--dim)", overflowWrap: "anywhere" }}>
          {why.map((it) => (/[.?!]$/.test(it) ? it : `${it}.`)).join(" ")}
        </span>
      )}
    </div>
    {children}
  </section>
);

function Marked({ text, marks }: { text: string; marks: Range[] }) {
  const parts: ReactNode[] = [];
  let at = 0;
  for (const it of [...marks].sort((a, b) => a.from - b.from)) {
    if (it.from < at || it.to <= it.from) continue;
    parts.push(text.slice(at, it.from), <mark key={it.from}>{text.slice(it.from, it.to)}</mark>);
    at = it.to;
  }
  return <span style={{ minWidth: 0 }}>{parts}{text.slice(at)}</span>;
}

const Paper = ({ text, marks, isPage = false }: { text: string; marks: Range[]; isPage?: boolean }) => (
  <div className="paper cmdp">
    <Pane most={220} isCommand label={isPage ? "What it asks about" : "The command"}>
      <code>{!isPage && <span aria-hidden style={{ color: "var(--c11)" }}>$</span>}<Marked text={text} marks={marks} /></code>
    </Pane>
    <span className="mored" aria-hidden><Icon of="DOWN" /></span>
  </div>
);

/** All that is about to be saved or turned on. */
const Sheet = ({ title, path, sections }: NonNullable<Ask["sheet"]>) => (
  <div className="at-page scroll" tabIndex={0} role="group" aria-label="What it asks about">
    <h3>{spelled(sentence(title || path.at(-1) || ""))}</h3>
    <p style={{ margin: "0 0 14px" }}>{path.map(spelled).join(" › ")}</p>
    <Sections of={sections} />
  </div>
);

/** What a workflow would do, and with what. */
function Flow({ of }: { of: Servo.WorkflowStart }) {
  const parts = useMemo(() => linesOf(of.steps), [of.steps]);
  return (
    <>
      <div className="fl-pane fl-small scroll" tabIndex={0} role="group" aria-label="Its steps"><FlowDiagram parts={parts} sizes={SIZES.card} isSmall /></div>
      <dl className="wgd fl-dl">
        {(of.inputs ?? []).map((it) => (
          <Fragment key={it.name}><dt>{spelled(sentence(it.name))}</dt><dd className={it.is_file ? "mk2 fl-f" : ""}>{spelled(it.value)}</dd></Fragment>
        ))}
        {commandsOf(of.steps).map((it, n) => <Fragment key={`runs ${n}`}><dt>{spelled(it.name)} runs</dt><dd className="mk2">{spelled(it.text)}</dd></Fragment>)}
        <dt>Limits</dt><dd>{spelled(sentence(of.limits))}</dd>
        {of.updates && <><dt>Updates</dt><dd>{spelled(sentence(of.updates))}</dd></>}
      </dl>
    </>
  );
}

interface Edit {
  glob: string;
  /** Whether Servo was asked about it as it stands. What Servo suggested itself is good. */
  isChecked: boolean;
  objection: string | null;
}

/** The line of a card for what the owner says in their own words. Return sends it. */
function Own({ at, ask, hint, send }: { at: Conversation; ask: Ask; hint: string; send?: () => void }) {
  return (
    <textarea
      className="qcom" rows={1} spellCheck aria-label={hint} placeholder={hint} value={at.ownFor(ask)} onChange={(event) => at.writesOwn(ask, event.target.value)}
      onKeyDown={(event) => {
        // A return that ends what an input method writes is not one to send with.
        if (!send || event.key !== "Enter" || event.shiftKey || event.altKey || event.nativeEvent.isComposing || event.keyCode === 229) return;
        event.preventDefault();
        if (!event.repeat && at.ownFor(ask).trim()) send();
      }}
    />
  );
}

/** What Escape does to `ask`: the answer that changes nothing. */
export function leaves(at: Conversation, ask: Ask) {
  const { question, bar, sheet } = ask;
  if (ask.isLater) at.closesLater(ask);
  else if (!question) at.refuses(ask);
  else if (bar) at.choose(question, [bar.no]);
  else if (sheet) at.choose(question, question.choices.slice(-1));
  else at.decline(question);
}

export function AskCard({ at, ask, count, focus, write }: { at: Conversation; ask: Ask; count: number; focus: number; write: () => void }) {
  const { question } = ask;
  const shown = at.questionIn(ask);
  const steps = ask.steps ? at.stepsOf(ask) : null;
  const given = steps?.replies.filter(Boolean).length ?? 0;
  const hasPreviews = !!shown?.previews.length;
  // Another step begins with what was chosen in it before.
  const starts = () => (steps && steps.replies[steps.at] ? chosenIn(steps.replies[steps.at]!) : (shown?.picked ?? []));
  const placed = () => {
    const chosen = shown && steps ? shown.choices.indexOf(starts()[0] ?? "") : -1;
    return chosen >= 0 ? chosen : (shown?.first ?? 0);
  };
  const [picked, setPicked] = useState<string[]>(starts);
  const [inView, setInView] = useState(placed);
  const lastStep = useRef(steps?.at);
  if (lastStep.current !== steps?.at) {
    lastStep.current = steps?.at;
    setPicked(starts());
    setInView(placed());
  }
  const [edits, setEdits] = useState<Edit[]>(() =>
    ask.rules.map((it) => ({ glob: it.pattern.pattern, isChecked: true, objection: null })),
  );
  const own = useRef<HTMLDivElement>(null);
  const calls = useRef(focus);
  useEffect(() => {
    if (focus !== calls.current) own.current?.querySelector<HTMLElement>("button.ch, button.choice")?.focus();
    calls.current = focus;
  }, [focus]);
  // What was asked first, which its program was shown for.
  const first = at.widgets.firstOf(ask);
  const [isBack, setBack] = useState(false);
  const showsFirst = isBack && !!first;
  const { bar } = ask;
  const { tells } = ask;
  const asked = shown?.words ?? null;
  const parts = asked === null ? null : isLong(asked) ? partsOf(asked) : { asks: asked, before: "" };
  const title = parts ? parts.asks && <Line text={parts.asks} />
    : steps ? (ask.steps![steps.at]?.text ?? "Check your answers")
    : tells?.before === ask.title ? null : ask.title;
  const pick = (choice: string) => once(() => at.choose(question!, [choice]));
  const areGood = edits.every((it) => it.isChecked && !it.objection);
  const [no, ...others] = ask.choices;
  const words = at.ownFor(ask).trim();
  const button = (choice: Ask["choices"][number], isLast: boolean) => {
    // Only these two keep a rule.
    const lasts = ask.rules.length > 0 && (choice.kind === "always" || choice.kind === "session");
    const detail = lasts ? edits.map((it) => it.glob).join(", ") : choice.detail;
    return (
      <button
        key={choice.name} type="button" className={`ch ${isLast ? "go" : ""}`} disabled={lasts && !areGood}
        title={detail ? `${choice.name}: ${detail}` : choice.name}
        onClick={once(() => (choice.kind === "no" ? at.refuses(ask) : at.answer(ask, choice, lasts ? edits.map((it) => it.glob) : undefined)))}
      >
        {choice.name}
      </button>
    );
  };
  return (
    <div ref={own}>
      <Shell
        name="Servo is asking" title={title} hint={tells?.after} why={showsFirst ? first!.reasons : ask.reasons} count={count}
        write={ask.isLater ? undefined : write}
        later={ask.isLater ? () => at.closesLater(ask) : undefined}
        over={steps && (
          <div className="qts" role="group" aria-label="Questions">
            {ask.steps!.map((it, n) => (
              <button key={n} type="button" className={n === steps.at ? "on" : ""} aria-current={n === steps.at ? "step" : undefined} onClick={() => at.goes(ask, n)}>
                {steps.replies[n] && <span aria-label="Answered">✓</span>}{it.title}
              </button>
            ))}
          </div>
        )}
        skip={question && !bar && !ask.sheet ? () => at.decline(question) : undefined}
      >
        {tells?.before && <div className="qlong"><Pane most={96} label="What to know before you answer"><div><Rich text={lined(tells.before)} /></div></Pane></div>}
        {parts?.before && (
          <div className="qmd" key={steps?.at} style={{ "--rest": `${roomOf(shown!, !!steps)}px` } as CSSProperties}>
            <Pane most={96} isCommand label="What to know before you answer"><div><Rich text={noted(parts.before)} /></div></Pane>
          </div>
        )}
        {ask.old && <div className="aold"><Ui of="newer" size={15} />{ask.old}</div>}
        {ask.warning && <span style={{ color: "var(--need)", lineHeight: "19px" }}>{ask.warning}</span>}
        {showsFirst ? <QuestionLines lines={first!.lines!} /> : ask.lines && <QuestionLines lines={ask.lines} />}
        {ask.sheet && <Sheet {...ask.sheet} />}
        {ask.flow && <Flow of={ask.flow} />}
        {ask.page && !showsFirst && <Paper text={ask.page} marks={ask.marks} isPage />}
        {ask.command && <Paper text={ask.command} marks={ask.page ? [] : ask.marks} />}
        {ask.ports && <div className="ports"><span>{ask.ports.map((it) => <b key={it}>localhost:{it}</b>)}</span></div>}
        {ask.rules.length > 0 && (
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            {ask.rules.map((rule, n) => (
              <RuleRow
                key={n} at={at} rule={rule} edit={edits[n]!}
                change={(edit) => setEdits((all) => all.map((it, m) => (m === n ? edit : it)))}
              />
            ))}
          </div>
        )}
        {bar ? (
          <div className="askb">
            <button type="button" className="ch" onClick={pick(bar.no)}>{bar.no}</button>
            <span className="wgas">
            {bar.look ? <button type="button" className="ch" onClick={once(() => at.looksInto(ask))}>{lookName(bar.look)}</button>
            : first && <button type="button" className="ch" onClick={() => setBack(!isBack)}>{isBack ? lookName(first.bar!.look!) : "Back"}</button>}
            {bar.yes.map((it) => <button key={it} type="button" className={`ch ${it === "Turn it on" ? "go" : ""}`} onClick={pick(it)}>{it}</button>)}
            </span>
          </div>
        ) : question && ask.sheet ? (
          // Its last answer changes nothing, and its first does the most.
          <div className="askb">
            {question.choices.slice(-1).map((it) => <button key={it} type="button" className="ch" onClick={pick(it)}>{spelled(it)}</button>)}
            <span style={{ flex: 1 }} />
            {question.choices.slice(0, -1).reverse().map((it, n, all) => (
              <button key={it} type="button" className={`ch ${n === all.length - 1 ? "go" : ""}`} title={question.notes[question.choices.indexOf(it)] || undefined} onClick={pick(it)}>{spelled(it)}</button>
            ))}
          </div>
        ) : question ? (
          <>
            {steps && !shown ? <Summary at={at} ask={ask} steps={steps} /> : shown && (
              <Answers
                key={steps?.at} question={shown} picked={picked} setPicked={setPicked} inView={inView} look={setInView}
                given={steps ? steps.replies[steps.at] ?? null : null} choose={(choices) => at.choose(shown, choices)}
              />
            )}
            {shown?.takesWords ? <Own at={at} ask={ask} hint={shown.choices.length ? "Or answer in your own words" : "Answer"} send={() => {
              // With some of the choices, the words go along with them.
              if (shown.takesSeveral && picked.length) at.choose(shown, shown.choices.filter((it) => picked.includes(it)));
              else at.replyWith(ask);
            }} />
            : shown?.takesComment && <Own at={at} ask={ask} hint="Add a comment that goes with your choice" />}
            {(steps || shown?.takesSeveral || hasPreviews) && (
              <div className="askb">
                <span style={{ flex: 1, color: "var(--dim)", fontSize: 13 }}>{steps && !shown && !given ? "Nothing is answered yet." : ""}</span>
                {steps && steps.at > 0 && <button type="button" className="ch" onClick={() => at.goes(ask, steps.at - 1)}>Back</button>}
                {steps && shown && (
                  <button type="button" className="ch" onClick={() => at.goes(ask, steps.at + 1)}>
                    {steps.replies[steps.at] || (shown.takesWords && words) ? "Next" : "Leave out"}
                  </button>
                )}
                {shown?.takesSeveral ? (
                  <button
                    type="button" className="ch go" disabled={!picked.length && !shown.allowsBlank && !(shown.takesWords && words)}
                    // In the order that the model named them.
                    onClick={once(() => at.choose(shown, shown.choices.filter((it) => picked.includes(it))))}
                  >
                    {steps ? "Choose" : "Answer"}
                  </button>
                ) : shown && hasPreviews && (
                  <button type="button" className="ch go" onClick={once(() => at.choose(shown, [shown.choices[inView]!]))}>Choose</button>
                )}
                {steps && !shown && (
                  <button type="button" className="ch go" disabled={!given} onClick={once(() => at.sends(ask))}>
                    {given && given < steps.replies.length ? `Send ${given} of ${steps.replies.length}` : "Send"}
                  </button>
                )}
              </div>
            )}
          </>
        ) : (
          <>
            {takesReason(ask) && <Own at={at} ask={ask} hint="No, and tell it what to do instead" send={() => at.refuses(ask)} />}
            <div className="askb">
              {no && button(no, false)}
              <span style={{ flex: 1 }} />
              {others.map((it, n) => button(it, n === others.length - 1))}
            </div>
          </>
        )}
      </Shell>
    </div>
  );
}

/** About how high the answers to `question` are, which stay in view below it. */
const roomOf = ({ choices, notes, previews, takesSeveral }: Question, isOneOfSeveral: boolean) =>
  Math.max(choices.length * (notes.some(Boolean) ? 58 : 42), previews.length ? 250 : 0) + (isOneOfSeveral || takesSeveral || previews.length ? 46 : 0);

/** The choices of a question, and what they would look like when it says so. */
function Answers({ question, picked, setPicked, inView, look, given, choose }: {
  question: Question; picked: string[]; setPicked: (to: string[]) => void; inView: number; look: (at: number) => void;
  given: Steps["replies"][number]; choose: (choices: string[]) => void;
}) {
  const { choices, takesSeveral, previews, recommended, notes } = question;
  const chosen = chosenIn(given);
  const words = wordsIn(given);
  const list = choices.length > 0 && (
    <div role="group" aria-label="Answers" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
      {choices.map((it, n) => {
        const isOn = picked.includes(it);
        const pick = () => {
          look(n);
          if (takesSeveral) setPicked(isOn ? picked.filter((one) => one !== it) : [...picked, it]);
        };
        const isMarked = !takesSeveral && (previews.length ? n === inView : chosen.includes(it));
        return (
          <button
            key={n} type="button" className={`choice ${isMarked ? "on" : ""}`} onClick={takesSeveral || previews.length ? pick : once(() => choose([it]))}
            {...(takesSeveral ? { role: "checkbox", "aria-checked": isOn } : previews.length ? { "aria-pressed": n === inView } : {})}
          >
            {takesSeveral && (
              <span className="li" style={{ display: "flex" }}>
                <span className={`bx ${isOn ? "on" : ""}`} style={{ marginTop: 0 }}>{isOn && <Icon of="TICK" />}</span>
              </span>
            )}
            <span style={{ flex: 1, minWidth: 0 }}>
              <span className="chn"><span>{question.takesComment ? capital(spelled(it)) : spelled(it)}</span>{n === recommended && <em>Recommended</em>}</span>
              {notes[n] && <span style={{ display: "block", color: "var(--dim)", fontSize: 12.5, lineHeight: "18px" }}>{question.words === null ? notes[n] : <Label text={notes[n]!} />}</span>}
            </span>
            {!takesSeveral && !previews.length && <Icon of="CHEV" />}
          </button>
        );
      })}
    </div>
  );
  return (
    <>
      {previews.length ? <div className="qcols">{list}<Preview text={previews[inView] ?? ""} isMarkdown={question.words !== null} /></div> : list}
      {words && <div className="qpv"><small>Your answer</small><p>{spelled(words)}</p></div>}
    </>
  );
}

function Preview({ text, isMarkdown }: { text: string; isMarkdown: boolean }) {
  const isRich = isMarkdown && isWritten(text);
  const lines = useMemo(() => {
    const it = previewOf(text);
    return isRich ? [] : colored(spelled(it.text), it.language);
  }, [text, isRich]);
  if (isRich) return <div className="qpv"><small>Preview</small><div className="qpm scroll" tabIndex={0} role="group" aria-label="Preview"><Rich text={noted(text)} /></div></div>;
  return (
    <div className="qpv">
      <small>Preview</small>
      <pre tabIndex={0} aria-label="Preview">
        {lines.map((line, n) => (
          <div key={n}>{line.map((it, m) => <span key={m} style={inked(it.color)}>{it.text}</span>)}</div>
        ))}
      </pre>
    </div>
  );
}

/** What was answered, before it is sent. */
const Summary = ({ at, ask, steps }: { at: Conversation; ask: Ask; steps: Steps }) => (
  <div className="qsum scroll" role="list" aria-label="Your answers">
    {ask.steps!.map((it, n) => {
      const reply = steps.replies[n] ?? null;
      const said = saidIn(reply);
      const chosen = chosenIn(reply);
      const place = chosen.length === 1 ? it.choices.indexOf(chosen[0]!) : -1;
      const note = it.notes[place];
      const preview = it.previews[place];
      return (
        <div key={n} role="listitem" className={preview ? "qrow looks" : "qrow"}>
          <span className={`qdot ${said ? "on" : ""}`} aria-hidden>{said && <Icon of="TICK" />}</span>
          <div className="qsaid">
            <small>{it.title}</small>
            <strong className={said ? "" : "no"}>{said ?? "Not answered"}</strong>
            {note && <small>{it.words === null ? note : <Label text={note} />}</small>}
          </div>
          {preview && <Preview text={preview} isMarkdown={it.words !== null} />}
          <button type="button" className="tx" aria-label={`${said ? "Change" : "Answer"}: ${it.title}`} onClick={once(() => at.goes(ask, n))}>{said ? "Change" : "Answer"}</button>
        </div>
      );
    })}
  </div>
);

/** A question that the model goes on without, until the owner opens it. */
export const LaterCard = ({ at, all }: { at: Conversation; all: Ask[] }) => (
  <section className="glass ask qlater" aria-label="A question waits for you">
    <strong>{all[0]!.title}</strong>
    {all.length > 1 && <span>1 of {all.length}</span>}
    <button type="button" className="ch" onClick={once(() => at.opensLater(all[0]!))}>Answer</button>
  </section>
);

/** A card that the owner made one line, so that they can write a message. */
export const FoldedCard = ({ title, code, open }: { title: string; code?: string | undefined; open: () => void }) => (
  <section className="glass ask qlater" aria-label="Servo is asking">
    <strong>{title}</strong>
    {code && <code>{code}</code>}
    <button type="button" className="ch" onClick={once(open)}>Answer</button>
  </section>
);

function RuleRow({ at, rule, edit, change }: { at: Conversation; rule: Rule; edit: Edit; change: (edit: Edit) => void }) {
  const latest = useRef(change);
  latest.current = change;
  const { glob, isChecked } = edit;
  useEffect(() => {
    if (isChecked) return;
    let isOver = false;
    const timer = setTimeout(async () => {
      const objection = await at.objection(glob, rule);
      // It may have been changed while Servo thought.
      if (!isOver) latest.current({ glob, isChecked: true, objection });
    }, 150);
    return () => {
      isOver = true;
      clearTimeout(timer);
    };
  }, [at, rule, glob, isChecked]);
  return (
    <div className="rule">
      <label>
        <span>{lead(rule)}</span>
        <input
          type="text" className="well" aria-label="What This session and Always allow" spellCheck={false} value={glob}
          // What it said about the text before stands until there is an answer about this one.
          onChange={(event) => change({ glob: event.target.value, isChecked: false, objection: edit.objection })}
        />
      </label>
      <p style={edit.objection ? { color: "var(--bad)" } : {}}>{edit.objection ?? covers(rule, glob)}</p>
    </div>
  );
}

/** What the card of `need` asks. */
export function needTitle(need: Servo.Need): string {
  switch (need.kind) {
    case "trust": return `Do you trust ${spelled(short(need.root))}?`;
    case "provider": return "No model is set up yet";
    case "stop_old": return `This session runs with Servo ${spelled(need.version)}`;
    case "locked": return "Another Servo has this session open";
    default: return "Servo needs something that this app doesn't know";
  }
}

export function NeedCard({ at, need }: { at: Conversation; need: Servo.Need }) {
  const cancel = <button type="button" className="ch" onClick={once(() => at.dismissNeed())}>Cancel</button>;
  const go = (name: string, act: () => void) => <button type="button" className="ch go" onClick={once(act)}>{name}</button>;
  const again = <>{cancel}<span style={{ flex: 1 }} />{go("Try again", () => at.again())}</>;
  const card = (why: string, buttons: ReactNode, more?: ReactNode) => (
    <Shell name="Servo is asking" title={needTitle(need)} why={[why]}>{more}<div className="askb">{buttons}</div></Shell>
  );
  switch (need.kind) {
    case "trust": {
      const answer = (accept: boolean) => () => at.again({ trust: { accept, digest: need.digest } });
      const things = [...need.files, ...need.keys].map(spelled).join("\n");
      return card(
        "It has files that change what Servo does and can run commands.",
        <>
          <button type="button" className="ch" onClick={once(answer(false))}>Don't trust</button>
          <span style={{ flex: 1 }} />{cancel}{go("Trust this folder", answer(true))}
        </>,
        things && <Paper text={things} marks={[]} isPage />,
      );
    }
    case "provider":
      return card(
        "Choose who runs your models, and which one you start with.",
        <>{cancel}<span style={{ flex: 1 }} />{go("Set up a model…", () => at.setUp())}</>,
      );
    case "stop_old":
      return card(
        "It has to stop before this version can open it. What it is doing ends.",
        <>{cancel}<span style={{ flex: 1 }} />{go("Stop it and open", () => at.again({ stop_old: true }))}</>,
      );
    case "locked":
      return card(
        `Close it there first.${need.pid ? ` It is the process ${need.pid}.` : ""}`, again,
      );
    default: return card("Update the app.", again);
  }
}
