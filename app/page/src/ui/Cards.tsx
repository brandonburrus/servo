import type * as Servo from "servo-protocol";
import { Fragment, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { type Ask, type Rule, covers, lead, lookName } from "../model/ask";
import type { Conversation } from "../model/conversation";
import { SIZES, commandsOf, linesOf } from "../model/flow-drawing";
import { type Range, short, spelled } from "../model/seen";
import { sentence } from "../model/words";
import { FlowDiagram } from "./FlowDiagram";
import { Icon, Ui } from "./icons";
import { Pane } from "./Parts";
import { QuestionLines } from "./QuestionLines";
import { Sections } from "./Sections";

/** The second press of a double click belongs to the card that is gone. */
const once = (act: () => void) => (event: React.MouseEvent) => {
  if (event.detail <= 1) act();
};

const Shell = ({ name, title, why, count, skip, children }: {
  name: string; title: string; why: string[]; count?: number; skip?: (() => void) | undefined; children: ReactNode;
}) => (
  <section
    className="glass ask" aria-label={name}
    style={{ margin: "0 0 8px", boxSizing: "border-box", borderRadius: 24, padding: "16px 16px 14px", display: "flex", flexDirection: "column", gap: 12 }}
  >
    <div style={{ display: "flex", flexDirection: "column", gap: 2, position: "relative" }}>
      <span style={{ position: "absolute", right: 0, top: -3, display: "flex", alignItems: "center", color: "var(--dim)", fontSize: 12 }}>
        {(count ?? 1) > 1 && <span style={{ padding: "0 8px", lineHeight: "28px" }}>1 of {count}</span>}
        {skip && <button type="button" className="tx" title="Tell the model that you don't answer" onClick={once(skip)}>Skip</button>}
      </span>
      <h2 style={{ margin: 0, paddingRight: 52, fontSize: 15, lineHeight: "21px", fontWeight: 600 }}>{title}</h2>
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

export function AskCard({ at, ask, count, focus }: { at: Conversation; ask: Ask; count: number; focus: number }) {
  const [picked, setPicked] = useState<string[]>(ask.question?.picked ?? []);
  const [edits, setEdits] = useState<Edit[]>(() =>
    ask.rules.map((it) => ({ glob: it.pattern.pattern, isChecked: true, objection: null })),
  );
  const own = useRef<HTMLDivElement>(null);
  const calls = useRef(focus);
  useEffect(() => {
    if (focus !== calls.current) own.current?.querySelector<HTMLElement>("button.ch, button.choice")?.focus();
    calls.current = focus;
  }, [focus]);
  const { question } = ask;
  // What was asked first, which its program was shown for.
  const first = at.widgets.firstOf(ask);
  const [isBack, setBack] = useState(false);
  const showsFirst = isBack && !!first;
  const { bar } = ask;
  const pick = (choice: string) => once(() => at.choose(question!, [choice]));
  const areGood = edits.every((it) => it.isChecked && !it.objection);
  const [no, ...others] = ask.choices;
  const button = (choice: Ask["choices"][number], isLast: boolean) => {
    // Only these two keep a rule.
    const lasts = ask.rules.length > 0 && (choice.kind === "always" || choice.kind === "session");
    const detail = lasts ? edits.map((it) => it.glob).join(", ") : choice.detail;
    return (
      <button
        key={choice.name} type="button" className={`ch ${isLast ? "go" : ""}`} disabled={lasts && !areGood}
        title={detail ? `${choice.name}: ${detail}` : choice.name}
        onClick={once(() => at.answer(ask, choice, lasts ? edits.map((it) => it.glob) : undefined))}
      >
        {choice.name}
      </button>
    );
  };
  return (
    <div ref={own}>
      <Shell
        name="Servo is asking" title={ask.title} why={showsFirst ? first!.reasons : ask.reasons} count={count}
        skip={question && !bar && !ask.sheet ? () => at.decline(question) : undefined}
      >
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
            {question.choices.length > 0 && (
              <div role="group" aria-label="Answers" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                {question.choices.map((it, n) => {
                  const isOn = picked.includes(it);
                  const pick = question.takesSeveral
                    ? () => setPicked(isOn ? picked.filter((one) => one !== it) : [...picked, it])
                    : once(() => at.choose(question, [it]));
                  return (
                    <button key={n} type="button" className="choice" onClick={pick} {...(question.takesSeveral ? { role: "checkbox", "aria-checked": isOn } : {})}>
                      {question.takesSeveral && (
                        <span className="li" style={{ display: "flex" }}>
                          <span className={`bx ${isOn ? "on" : ""}`} style={{ marginTop: 0 }}>{isOn && <Icon of="TICK" />}</span>
                        </span>
                      )}
                      <span style={{ flex: 1 }}>
                        {spelled(it)}
                        {question.notes[n] && <span style={{ display: "block", color: "var(--dim)", fontSize: 12.5, lineHeight: "18px" }}>{question.notes[n]}</span>}
                      </span>
                      {!question.takesSeveral && <Icon of="CHEV" />}
                    </button>
                  );
                })}
              </div>
            )}
            {question.takesSeveral && (
              <div className="askb">
                <span style={{ flex: 1 }} />
                <button
                  type="button" className="ch go" disabled={!picked.length && !question.allowsBlank}
                  // In the order that the model named them.
                  onClick={once(() => at.choose(question, question.choices.filter((it) => picked.includes(it))))}
                >
                  Answer
                </button>
              </div>
            )}
          </>
        ) : (
          <div className="askb">
            {no && button(no, false)}
            <span style={{ flex: 1 }} />
            {others.map((it, n) => button(it, n === others.length - 1))}
          </div>
        )}
      </Shell>
    </div>
  );
}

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

export function NeedCard({ at, need }: { at: Conversation; need: Servo.Need }) {
  const cancel = <button type="button" className="ch" onClick={once(() => at.dismissNeed())}>Cancel</button>;
  const go = (name: string, act: () => void) => <button type="button" className="ch go" onClick={once(act)}>{name}</button>;
  const again = <>{cancel}<span style={{ flex: 1 }} />{go("Try again", () => at.again())}</>;
  const card = (title: string, why: string, buttons: ReactNode, more?: ReactNode) => (
    <Shell name="Servo is asking" title={title} why={[why]}>{more}<div className="askb">{buttons}</div></Shell>
  );
  switch (need.kind) {
    case "trust": {
      const answer = (accept: boolean) => () => at.again({ trust: { accept, digest: need.digest } });
      const things = [...need.files, ...need.keys].map(spelled).join("\n");
      return card(
        `Do you trust ${spelled(short(need.root))}?`, "It has files that change what Servo does and can run commands.",
        <>
          <button type="button" className="ch" onClick={once(answer(false))}>Don't trust</button>
          <span style={{ flex: 1 }} />{cancel}{go("Trust this folder", answer(true))}
        </>,
        things && <Paper text={things} marks={[]} isPage />,
      );
    }
    case "provider":
      return card(
        "No model is set up yet", "Choose who runs your models, and which one you start with.",
        <>{cancel}<span style={{ flex: 1 }} />{go("Set up a model…", () => at.setUp())}</>,
      );
    case "stop_old":
      return card(
        `This session runs with Servo ${spelled(need.version)}`,
        "It has to stop before this version can open it. What it is doing ends.",
        <>{cancel}<span style={{ flex: 1 }} />{go("Stop it and open", () => at.again({ stop_old: true }))}</>,
      );
    case "locked":
      return card(
        "Another Servo has this session open",
        `Close it there first.${need.pid ? ` It is the process ${need.pid}.` : ""}`, again,
      );
    default: return card("Servo needs something that this app doesn't know", "Update the app.", again);
  }
}
