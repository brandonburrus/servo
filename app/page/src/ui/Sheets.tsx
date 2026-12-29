import type * as Servo from "servo-protocol";
import { type ReactNode, useContext, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import { destination } from "../model/rich";
import { spelled } from "../model/seen";
import type { Sheet, SheetOf, Slash } from "../model/slash";
import { useStore } from "../model/store";
import { capital } from "../model/words";
import { BrowserPage } from "./Browser";
import { Dialog } from "./Dialog";
import { Icon, Logo } from "./icons";
import { Cell, PageParts, Spans, toneOf } from "./PageParts";
import { useCopy } from "./Parts";
import { OpenLink, Rich } from "./Rich";
import { RowView, Told, wholes } from "./Rows";
import { UsageDialog } from "./Usage";

/** What the commands of a conversation show and ask, each in a dialog. */
export function Sheets({ at, desk, offers }: { at: Conversation; desk: Desk; offers: Servo.ModelOffers | null }) {
  const slash = useStore(at.slash);
  const [win] = useState(() => document.querySelector(".win"));
  // A page that is only there to ask on is not shown.
  const shown = slash.sheets.filter((it) => !(it.is === "page" && it.content.type === "browser" && it.content.browser.bare) && !isBlank(it));
  if (!win || !shown.length) return null;
  return createPortal(shown.map((it) => <One key={it.key} it={it} slash={slash} at={at} desk={desk} offers={offers} />), win);
}

/** A page without rows or words, behind a question that says all there is. */
const isBlank = (it: Sheet) =>
  it.is === "page" && it.content.type === "browser" && !it.content.browser.rows.length && !it.content.browser.empty?.length && !it.content.browser.actions?.length;

function One({ it, slash, at, desk, offers }: { it: Sheet; slash: Slash; at: Conversation; desk: Desk; offers: Servo.ModelOffers | null }): ReactNode {
  const close = () => slash.close(it);
  switch (it.is) {
    case "page":
      return it.content.type === "browser" || it.content.type === "diagram"
        ? <BrowserPage slash={slash} page={it} /> : <PlainPage slash={slash} page={it} />;
    case "question": return <QuestionDialog slash={slash} it={it} />;
    case "pick":
      return (
        <Picks
          title={it.title} close={close} take={(n) => slash.answer(it, { index: n })}
          items={it.items.map((one) => ({ name: one.label, note: one.detail, tag: one.trailing }))}
        />
      );
    case "models": return <Models it={it} slash={slash} />;
    case "form": return <InputsDialog it={it} slash={slash} />;
    case "ask": return <AskDialog it={it} slash={slash} />;
    case "agent": return <AgentDialog it={it} at={at} close={close} />;
    case "text":
      return <Dialog title={it.title} width={720} close={close}><div className="scroll sbody"><Rich text={it.text} /></div></Dialog>;
    case "aside": return <AsideDialog it={it} at={at} close={close} />;
    case "usage": return <UsageDialog at={at} desk={desk} offers={offers} close={close} />;
    default: return null;
  }
}

function PlainPage({ slash, page }: { slash: Slash; page: SheetOf<"page"> }) {
  const { content } = page;
  const [open, setOpen] = useState<{ row: number; parts: Servo.PagePart[] } | null>(null);
  return (
    <Dialog title={page.title} width={720} close={() => slash.close(page)} back={open ? () => setOpen(null) : undefined}>
      <div className="scroll sbody">
        {open ? <PageParts parts={open.parts} />
        : content.type === "text" ? <Rich text={content.text} />
        : content.type === "parts" ? <PageParts parts={content.parts} />
        : content.type === "table" ? (
          <div className="sgrid" style={{ gridTemplateColumns: `repeat(${content.columns.length},auto)` }}>
            <div className="gline ghead">{content.columns.map((it, n) => <span key={n}>{spelled(it)}</span>)}</div>
            <section><div className="card2">
              {content.rows.map((it, row) => (
                <div key={row} className="mrow">
                  <button type="button" className="mbt gline" disabled={!it.has_detail} onClick={() => void slash.read(page, row, null).then((parts) => setOpen({ row, parts }))}>
                    {content.columns.map((_, n) => <span key={n} className={n ? "cell" : ""}>{spelled(it.cells[n] ?? "")}</span>)}
                  </button>
                </div>
              ))}
            </div></section>
          </div>
        ) : <p className="pnote">This app is too old to show this page.</p>}
      </div>
      {page.said && <footer><span className="cut2" role="status">{spelled(page.said)}</span></footer>}
    </Dialog>
  );
}

/** A second press of a double click answers nothing. */
const once = (act: () => void) => (event: React.MouseEvent) => {
  if (event.detail <= 1) act();
};

const Buttons = ({ close, verb, isReady = true, go }: { close: () => void; verb: string; isReady?: boolean; go: () => void }) => (
  <div className="sbtns">
    <button type="button" className="ch lt" onClick={close}>Cancel</button>
    <button type="button" className="ch go" disabled={!isReady} onClick={once(go)}>{verb}</button>
  </div>
);

/** What a goal is, in the app's own words. Servo asks for it as for any other form. */
const GOAL: Record<string, string> = {
  Check: "A command that has to succeed", "Turns at most": "How often Servo starts again",
};

function QuestionDialog({ slash, it }: { slash: Slash; it: SheetOf<"question"> }) {
  const { question } = it;
  const close = () => slash.close(it);
  const answer = (reply: Servo.PageAnswer) => slash.answer(it, { answer: reply });
  if (question.page) return <ReadFirst page={question.page} choices={question.choices ?? []} close={close} answer={answer} />;
  if (question.form) return <FormDialog it={it} form={question.form} close={close} answer={answer} />;
  return <Plain slash={slash} it={it} close={close} answer={answer} />;
}

/** The way to a question says where it belongs, and its last step is what it is about. */
const titleOf = (it: SheetOf<"question">) => spelled(it.question.title || it.question.path?.at(-1) || it.title);
const Way = ({ path }: { path: string[] | undefined }) =>
  path && path.length > 1 ? <p className="pnote sway">{path.map(spelled).join(" › ")}</p> : null;

function Plain({ slash, it, close, answer }: { slash: Slash; it: SheetOf<"question">; close: () => void; answer: (it: Servo.PageAnswer) => void }) {
  const { question } = it;
  const { field, code } = question;
  const choices = question.choices ?? [];
  const [text, setText] = useState(field?.text ?? "");
  const [preview, setPreview] = useState<Servo.PagePart[]>([]);
  const [isCopied, copy] = useCopy(() => code?.text ?? "");
  const send = () => answer({ typed: text });
  useEffect(() => {
    // It is for the person to take somewhere else at once.
    if (code) copy();
  }, [code?.text]);
  useEffect(() => {
    if (!it.hasPreviews) return;
    let isOver = false;
    const timer = setTimeout(() => void slash.preview(it, text).then((parts) => !isOver && setPreview(parts)), 150);
    return () => {
      isOver = true;
      clearTimeout(timer);
    };
  }, [text]);
  const list = useRef<HTMLDivElement>(null);
  return (
    <Dialog title={titleOf(it)} width={560} close={close}>
      <Way path={question.title ? question.path : question.path?.slice(0, -1)} />
      <div className="scroll sbody">
        {question.text && question.text.length > 0 && <PageParts parts={question.text} />}
        {code && (
          <button type="button" className="scode" title="Copy it" aria-label="Copy the code" onClick={copy}>
            <code>{spelled(code.text)}</code><span className="sm2">{isCopied ? "Copied" : "Copy"}</span>
          </button>
        )}
        {code?.under && <PageParts parts={code.under} />}
        {field && (field.lines ? (
          <textarea
            className="well garea" rows={5} aria-label={titleOf(it)} placeholder={field.hint} value={text} data-first spellCheck={!field.secret}
            onChange={(event) => setText(event.target.value)} onKeyDown={(event) => event.key === "Enter" && event.metaKey && send()}
          />
        ) : (
          <input
            type={field.secret ? "password" : "text"} className="well sline" aria-label={titleOf(it)} placeholder={field.hint} value={text} data-first
            spellCheck={false} autoComplete="off" onChange={(event) => setText(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && !event.nativeEvent.isComposing && send()}
          />
        ))}
        {preview.length > 0 && <PageParts parts={preview} />}
        {question.error && <p className="serr" role="alert">{spelled(question.error)}</p>}
        {choices.length > 0 && (
          <div
            ref={list} role="group" aria-label="Answers" className="schoices"
            onKeyDown={(event) => arrows(event, list.current!)}
          >
            {choices.map((one, n) => (
              <Choice
                key={n} name={one.label} note={one.note} opens={one.opens} isFirst={!field && n === (question.start ?? 0)}
                take={() => answer({ chosen: n })}
              />
            ))}
          </div>
        )}
        {question.waits && question.waits.length > 0 && <p className="pnote"><Spans spans={question.waits} /></p>}
      </div>
      {field && <Buttons close={close} verb={question.verb ?? "OK"} go={send} />}
    </Dialog>
  );
}

/** Up and down go through the buttons of a list. */
function arrows(event: React.KeyboardEvent, list: HTMLElement) {
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  const all = [...list.querySelectorAll<HTMLElement>("button")];
  const at = all.indexOf(document.activeElement as HTMLElement);
  all[(at + (event.key === "ArrowDown" ? 1 : -1) + all.length) % all.length]?.focus();
  event.preventDefault();
}

function Choice({ name, note, tag, icon, opens, isFirst, take }: {
  name: string; note?: string | null | undefined; tag?: string | null | undefined; icon?: ReactNode; opens?: string | null | undefined; isFirst: boolean; take: () => void;
}) {
  const open = useContext(OpenLink);
  const link = opens ? destination(opens) : null;
  return (
    <button type="button" className="choice" data-first={isFirst || undefined} title={link ?? undefined} onClick={once(link ? () => open(link) : take)}>
      {icon}
      <span style={{ flex: 1, minWidth: 0 }}>{spelled(name)}{note && <span className="ds">{spelled(note)}</span>}</span>
      {tag && <span className="sm2">{spelled(tag)}</span>}
      {link && <Icon of="OUT" />}
    </button>
  );
}

const Switch = ({ name, isOn, isOff = false, flip }: { name: string; isOn: boolean; isOff?: boolean; flip: () => void }) => (
  <button type="button" role="switch" className={`sw2 ${isOn && !isOff ? "on" : ""}`} aria-checked={isOn && !isOff} disabled={isOff} aria-label={name} onClick={flip}><i /></button>
);

function FormDialog({ it, form, close, answer }: { it: SheetOf<"question">; form: Servo.PageForm; close: () => void; answer: (it: Servo.PageAnswer) => void }) {
  const { question } = it;
  const fields = form.fields ?? [];
  const switches = form.switches ?? [];
  const items = form.items ?? [];
  const levels = form.levels ?? [];
  const [typed, setTyped] = useState(() => fields.map((one) => one.text ?? ""));
  const [on, setOn] = useState(() => switches.map((one) => !!one.on));
  const [picked, setPicked] = useState(() => items.flatMap((one, n) => (one.picked ? [n] : [])));
  const [level, setLevel] = useState(form.level ?? 0);
  const isGoal = question.path?.length === 1 && question.path[0] === "Goal" && fields[0]?.name === "Goal";
  // The one that has to be filled in has the most room.
  const main = fields.length > 1 && fields[0]?.needed ? 0 : -1;
  const isOn = (n: number): boolean => on[n]! && (switches[n]!.under == null || isOn(switches[n]!.under!));
  const isReady = fields.every((one, n) => !one.needed || typed[n]!.trim()) && (!items.length || picked.length > 0);
  const send = () => isReady && answer({ filled: { typed, on, picked, ...(levels.length ? { level } : {}) } });
  const type = (n: number) => (event: { target: { value: string } }) => setTyped((all) => all.map((one, m) => (m === n ? event.target.value : one)));
  const enter = (event: React.KeyboardEvent) => {
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      send();
    }
  };
  const hintOf = (one: Servo.FormField) => (isGoal && GOAL[one.name]) || one.hint;
  const chosen = levels[level];
  return (
    <Dialog title={isGoal ? "Set a goal" : titleOf(it)} width={560} close={close}>
      {isGoal ? <p className="slead">Servo keeps starting turns until this is true.</p> : <Way path={question.path?.slice(0, question.title ? undefined : -1)} />}
      <div className="scroll sbody" style={{ gap: 16 }}>
        {question.text && question.text.length > 0 && <PageParts parts={question.text} />}
        {main >= 0 && (
          <textarea
            className="well garea" rows={3} aria-label={fields[main]!.hint || fields[main]!.name} placeholder={isGoal ? "What has to be true at the end?" : fields[main]!.example || fields[main]!.hint}
            value={typed[main]} data-first={(form.field ?? 0) === main || undefined} onChange={type(main)} onKeyDown={enter}
          />
        )}
        {question.error && (!fields.length || (form.field ?? 0) === main) && <p className="serr" role="alert">{spelled(question.error)}</p>}
        {items.length > 0 && (
          <div className="card2" role="group" aria-label={titleOf(it)}>
            {items.map((one, n) => {
              const isPicked = picked.includes(n);
              return (
                <button key={n} type="button" className="srow sitem" role="checkbox" aria-checked={isPicked} onClick={() => setPicked(isPicked ? picked.filter((m) => m !== n) : [...picked, n].sort((a, b) => a - b))}>
                  <span className={`sbox ${isPicked ? "on" : ""}`}>{isPicked && <Icon of="TICK" />}</span>
                  <Cell it={one.name} /><span className="cut" style={{ flex: 1 }}>{spelled(one.text)}</span>
                  {one.note && <span className="sm2">{spelled(one.note)}</span>}
                </button>
              );
            })}
          </div>
        )}
        {fields.length > (main >= 0 ? 1 : 0) && (
          <div className="card2">
            {fields.map((one, n) => n === main ? null : (
              <label key={n} className="gfl">
                <span style={{ flex: 1, minWidth: 0 }}>
                  <span className="gl1">{spelled(one.name)}</span>
                  {question.error && n === (form.field ?? 0) ? <span className="gl2" role="alert" style={{ color: "var(--bad)" }}>{spelled(question.error)}</span>
                  : hintOf(one) && <span className="gl2">{spelled(hintOf(one)!)}</span>}
                </span>
                <input
                  type="text" className={`well gin ${isGoal && n > 1 ? "num" : ""}`} style={isGoal && n > 1 ? {} : { width: 230 }} spellCheck={false}
                  placeholder={one.example || (one.needed ? "" : "Optional")} value={typed[n]} data-first={n === (form.field ?? 0) || undefined} onChange={type(n)} onKeyDown={enter}
                />
              </label>
            ))}
          </div>
        )}
        {form.note && <p className="pnote">{spelled(form.note)}</p>}
        {switches.length > 0 && (
          <div className="card2">
            {switches.map((one, n) => (
              <div key={n} className="srow" style={one.under == null ? {} : { paddingLeft: 18 }}>
                <span style={{ flex: 1, fontSize: 14 }}>{spelled(one.label)}</span>
                <Switch name={one.label} isOn={on[n]!} isOff={one.under != null && !isOn(one.under)} flip={() => setOn((all) => all.map((was, m) => (m === n ? !was : was)))} />
              </div>
            ))}
          </div>
        )}
        {levels.length > 0 && (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {form.level_name && <h3 className="gh" style={{ margin: 0 }}>{spelled(form.level_name)}</h3>}
            <div className="well segs" role="group" aria-label={form.level_name ?? titleOf(it)} style={{ alignSelf: "flex-start" }}>
              {levels.map((one, n) => <button key={n} type="button" className={`sg ${n === level ? "on" : ""}`} aria-pressed={n === level} onClick={() => setLevel(n)}>{spelled(one.label)}</button>)}
            </div>
            {chosen && <p className="pnote" style={{ color: toneOf(chosen.tone) }}>{spelled([chosen.note, chosen.also && (chosen.while_on ?? []).every((n) => isOn(n)) ? chosen.also : ""].filter(Boolean).join(" "))}</p>}
          </div>
        )}
      </div>
      <Buttons close={close} verb={question.verb ?? "Save"} isReady={isReady} go={send} />
    </Dialog>
  );
}

/** Something that has to be read before any answer but the one that changes nothing. */
function ReadFirst({ page, choices, close, answer }: { page: Servo.QuestionPage; choices: Servo.PageChoice[]; close: () => void; answer: (it: Servo.PageAnswer) => void }) {
  const end = useRef<HTMLSpanElement>(null);
  const [isRead, setRead] = useState(false);
  useEffect(() => {
    const eye = new IntersectionObserver((all) => all.some((it) => it.isIntersecting) && setRead(true));
    eye.observe(end.current!);
    return () => eye.disconnect();
  }, []);
  const last = choices.length - 1;
  return (
    <Dialog title={spelled(page.path.at(-1) ?? "")} width={720} close={close}>
      <p className="slead">{spelled(page.about)}</p>
      <div className="scroll sbody">
        {page.sections.map((section, at) => (
          <section key={at}>
            <h3 className="gh">{spelled(section.title)}</h3>
            <div className="qlines">
              {section.lines.map((it, n) =>
                it.type === "field" ? <p key={n}><span className="sm2">{spelled(it.name)}</span> <span style={it.warns ? { color: "var(--need)" } : {}}>{spelled(it.value)}</span></p>
                : it.type === "added" || it.type === "removed" ? <p key={n} className={it.type === "added" ? "after" : "before"}>{it.type === "added" ? "+ " : "− "}{spelled(it.text)}</p>
                : it.type === "note" ? <p key={n} className="pnote">{spelled(it.text)}</p>
                : "text" in it ? <PageParts key={n} parts={[{ type: "text", text: it.text, ...("language" in it ? { language: it.language as string } : {}) }]} /> : null)}
            </div>
          </section>
        ))}
        <span ref={end} style={{ display: "block", height: 1 }} />
      </div>
      <div className="sbtns">
        {choices.map((it, n) => (
          <button key={n} type="button" className={n === 0 ? "ch go" : "ch lt"} style={{ order: last - n }} data-first={n === last || undefined} disabled={n !== last && !isRead} title={n !== last && !isRead ? "Read to the end first" : it.note} onClick={once(() => answer({ chosen: n }))}>{spelled(it.label)}</button>
        ))}
      </div>
    </Dialog>
  );
}

interface Pickable { name: string; note?: string | null | undefined; tag?: string | null | undefined; icon?: ReactNode; head?: string | undefined }

function Picks({ title, items, close, take }: { title: string; items: Pickable[]; close: () => void; take: (n: number) => void }) {
  const [typed, setTyped] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const low = typed.trim().toLowerCase();
  const shown = items.map((it, n) => ({ ...it, n })).filter((it) => `${it.name} ${it.note ?? ""}`.toLowerCase().includes(low));
  const hasSearch = items.length > 8;
  return (
    <Dialog
      title={spelled(title)} width={560} close={close}
      tools={hasSearch && (
        <label className="well sfind">
          <Icon of="FIND" />
          <input type="text" aria-label="Search" placeholder="Search" data-first spellCheck={false} value={typed} onChange={(event) => setTyped(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && shown[0] && take(shown[0].n)} />
        </label>
      )}
    >
      <div className="scroll sbody">
        <div ref={list} role="group" aria-label={title} className="schoices" onKeyDown={(event) => arrows(event, list.current!)}>
          {shown.map((it, at) => (
            <div key={it.n} style={{ display: "contents" }}>
              {it.head && it.head !== shown[at - 1]?.head && <h3 className="gh" style={{ margin: "8px 0 0" }}>{it.head}</h3>}
              <Choice name={it.name} note={it.note} tag={it.tag} icon={it.icon} isFirst={!hasSearch && at === 0} take={() => take(it.n)} />
            </div>
          ))}
          {!shown.length && <p className="pnote">{items.length ? `Nothing here has “${typed.trim()}”` : "There is nothing to choose from."}</p>}
        </div>
      </div>
    </Dialog>
  );
}

function Models({ it, slash }: { it: SheetOf<"models">; slash: Slash }) {
  const { offers } = it;
  const all = useMemo(
    () => offers.providers.flatMap((one) => one.models.filter((model) => !model.unusable).map((model) => ({ id: `${one.name}/${model.id}`, provider: one, model }))),
    [offers],
  );
  return (
    <Picks
      title={offers.role ? `Choose a model: ${offers.role}` : "Choose a model"} close={() => slash.close(it)}
      take={(n) => slash.answer(it, { pick: { model: all[n]!.id } })}
      items={all.map((one) => ({
        name: one.model.display_name ?? one.model.id, icon: <Logo provider={one.provider.name} size={15} />,
        head: spelled(one.provider.display_name ?? one.provider.name), tag: one.id === offers.current ? "Current" : null,
      }))}
    />
  );
}

/** The inputs of a command, such as those of a workflow. */
function InputsDialog({ it, slash }: { it: SheetOf<"form">; slash: Slash }) {
  const { form } = it;
  const [values, setValues] = useState<Record<string, string[]>>(() => Object.fromEntries(form.inputs.map((one) => [one.name, one.values?.length ? one.values : [""]])));
  const isReady = form.inputs.every((one) => one.optional || one.default != null || values[one.name]!.some((text) => text.trim()));
  const send = () =>
    isReady && slash.answer(it, {
      sent: true,
      values: Object.fromEntries(Object.entries(values).map(([name, all]) => [name, all.filter((text) => text.trim())]).filter(([, all]) => all!.length)),
    });
  const set = (name: string, all: string[]) => setValues((was) => ({ ...was, [name]: all }));
  return (
    <Dialog title={spelled(form.title)} width={560} close={() => slash.close(it)}>
      <div className="scroll sbody">
        <div className="card2">
          {form.inputs.map((one, at) => (
            <div key={one.name} className="gfl">
              <span style={{ flex: 1, minWidth: 0 }}>
                <span className="gl1">{spelled(capital(one.name))}</span>
                {one.about && <span className="gl2">{spelled(one.about)}</span>}
                {one.wrong && <span className="gl2" style={{ color: "var(--bad)" }}>{spelled(one.wrong)}</span>}
              </span>
              {one.takes === "choice" ? (
                <select className="well gin" style={{ width: 230 }} aria-label={one.name} value={values[one.name]![0]} onChange={(event) => set(one.name, [event.target.value])}>
                  {!values[one.name]![0] && <option value="">{one.default ?? "Choose"}</option>}
                  {one.choices.map((text) => <option key={text} value={text}>{text}</option>)}
                </select>
              ) : one.takes === "several" ? (
                <textarea
                  className="well garea" rows={3} style={{ width: 230, fontSize: 13, lineHeight: "20px" }} aria-label={one.name} placeholder="One on each line"
                  value={values[one.name]!.join("\n")} onChange={(event) => set(one.name, event.target.value.split("\n"))}
                />
              ) : (
                <input
                  type="text" className="well gin" style={{ width: 230 }} aria-label={one.name} data-first={at === 0 || undefined} spellCheck={false}
                  inputMode={one.takes === "number" ? "decimal" : "text"} placeholder={one.default ?? (one.optional ? "Optional" : one.takes === "file" ? "Path of a file" : "")}
                  value={values[one.name]![0]} onChange={(event) => set(one.name, [event.target.value])}
                  onKeyDown={(event) => event.key === "Enter" && !event.nativeEvent.isComposing && send()}
                />
              )}
            </div>
          ))}
        </div>
      </div>
      <Buttons close={() => slash.close(it)} verb="Start" isReady={isReady} go={send} />
    </Dialog>
  );
}

function AskDialog({ it, slash }: { it: SheetOf<"ask">; slash: Slash }) {
  const [text, setText] = useState("");
  const send = () => slash.answer(it, { answer: text });
  return (
    <Dialog title={spelled(it.question)} width={560} close={() => slash.close(it)}>
      <input
        type="text" className="well sline" aria-label={it.question} data-first value={text} onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => event.key === "Enter" && !event.nativeEvent.isComposing && send()}
      />
      <Buttons close={() => slash.close(it)} verb="OK" go={send} />
    </Dialog>
  );
}

function AsideDialog({ it, at, close }: { it: SheetOf<"aside">; at: Conversation; close: () => void }) {
  const [isDone, copy] = useCopy(() => it.text ?? "");
  return (
    <Dialog title="Side question" width={560} close={close}>
      <div className="scroll sbody" style={{ gap: 14 }}>
        <p style={{ margin: 0, fontSize: 15, lineHeight: "22px", fontWeight: 600, textWrap: "pretty" }}>{spelled(it.title)}</p>
        {it.error ? <Told isError text={it.error} />
        : it.text === null ? <span style={{ display: "flex", alignItems: "center", gap: 9, color: "var(--dim)" }}><Icon of="SPIN" />Thinking</span>
        : <Rich text={it.text} />}
      </div>
      {it.text !== null && (
        <div style={{ display: "flex", gap: 8 }}>
          <button type="button" className="ch lt" onClick={() => {
            at.write([at.draft, it.text!].filter(Boolean).join("\n\n"));
            close();
          }}>Put in message</button>
          <button type="button" className="ch lt" onClick={copy}>{isDone ? "Copied" : "Copy"}</button>
        </div>
      )}
    </Dialog>
  );
}

const NONE: never[] = [];

/** What an agent did so far. It is read again while it is looked at. */
function AgentDialog({ it, at, close }: { it: SheetOf<"agent">; at: Conversation; close: () => void }) {
  const [agent] = useState(() => Conversation.ofAgent(it.agent, at));
  useStore(agent);
  const transcript = useStore(agent.transcript);
  useEffect(() => {
    agent.look();
    const timer = setInterval(() => agent.look(), 2000);
    return () => clearInterval(timer);
  }, [agent]);
  const about = at.agents.find((one) => one.session_id === it.agent);
  return (
    <Dialog title={spelled(about?.label ?? "Agent")} width={820} close={close}>
      <div className="scroll sbody" style={{ gap: 22 }}>
        {transcript.hasOlder && <button type="button" className="tx" style={{ alignSelf: "center" }} onClick={() => agent.loadOlder()}>Show older</button>}
        {agent.notice && <Told isError text={agent.notice.message} hint={agent.notice.hint} />}
        {wholes(transcript.rows).map((one) => <RowView key={one.row.id} canUndo={false} next={null} whole={one} at={agent} cost={null} remedies={NONE} level={transcript.detail.commands} reply={() => ""} />)}
      </div>
    </Dialog>
  );
}
