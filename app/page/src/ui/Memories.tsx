import type * as Servo from "servo-protocol";
import { useEffect, useState } from "react";
import type { Desk } from "../model/desk";
import type { Memories as Model } from "../model/memories";
import type { Place } from "../model/place";
import { longAgo, onDay } from "../model/reflection";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { capital, noted, sentence } from "../model/words";
import { ComingRows } from "./Coming";
import { Dialog } from "./Dialog";
import { Icon, Ui } from "./icons";
import { Page, Wrong, once } from "./OwnPages";
import { Rich } from "./Rich";
import { isCommand } from "../model/system";

const BY: Record<string, string> = { owner: "you", model: "Servo", reflection: "Reflection" };
/** `Saved by you on Dec 19, in “Rate limiter”`. */
function savedOf(it: Servo.OwnMemory, desk: Desk): string {
  const by = BY[it.by];
  // A day has no time, so the middle of it is the same day everywhere.
  const at = it.saved ? Date.parse(`${it.saved}T12:00:00`) / 1000 : Number.NaN;
  const isToday = it.saved === new Date().toLocaleDateString("sv");
  const from = it.session ? desk.row(it.session)?.title : null;
  return [`Saved${by ? ` by ${by}` : ""}${Number.isNaN(at) ? "" : isToday ? " today" : ` ${onDay(at)}`}`, from && `in “${spelled(from)}”`].filter(Boolean).join(", ");
}
function askedOf({ memory, at }: Servo.WaitingMemory, desk: Desk): string {
  const from = memory.session ? desk.row(memory.session)?.title : null;
  return [capital(BY[memory.by] ?? "Servo"), longAgo(at), from && `in “${spelled(from)}”`].filter(Boolean).join(", ");
}

/** What Servo remembers, and what waits for the owner's yes. */
export function Memories({ desk, place }: { desk: Desk; place: Place }) {
  const all = useStore(desk.memories);
  const { isFront } = useStore(desk.notices);
  useEffect(() => {
    if (isFront) void all.read();
  }, [all, isFront]);
  useEffect(() => () => all.finds(""), [all]);
  const { waiting, shelves } = all;
  const isEmpty = !waiting.length && !shelves.length;
  return (
    <Page name="Memory">
      <div className="at-top">
        <label className="well rf-find"><Icon of="FIND" /><input type="text" data-find aria-label="Search memories" placeholder="Search" spellCheck={false} value={all.search} onChange={(event) => all.finds(event.target.value)} /></label>
      </div>
      <Wrong of={all.problem} />
      {!all.all ? !all.problem && <ComingRows label="Reading the memories" as="skf" rows={[280, 230, 310, 190]} /> : (
        <>
          {waiting.length > 0 && (
            <section aria-label="To approve">
              <h3 className="ph">To approve</h3>
              <div className="rf-aps">{waiting.map((it) => <Waits key={`${it.memory.cwd} ${it.memory.name}`} {...{ it, all, desk }} />)}</div>
            </section>
          )}
          {shelves.map(({ cwd, all: memories }) => {
            const name = cwd ? spelled(desk.nameOf(cwd)) : "In every project";
            return (
              <section key={cwd ?? ""} aria-label={name}>
                <h3 className="ph">{name}</h3>
                <div className="card2">{memories.map((it) => <One key={it.name} {...{ it, all, desk, place }} />)}</div>
              </section>
            );
          })}
          {isEmpty && <p className="at-lead">{all.search.trim() ? "No memory has these words." : "Servo remembers nothing yet. It saves what you would otherwise have to say again, and you can ask it to remember something."}</p>}
        </>
      )}
      {all.editing && <Edit key={all.editing.name} it={all.editing} all={all} />}
    </Page>
  );
}

function Waits({ it, all, desk }: { it: Servo.WaitingMemory; all: Model; desk: Desk }) {
  const { memory } = it;
  return (
    <div className="rf-ap">
      <span className="at-ic"><Ui of="brain" size={17} /></span>
      <div style={{ flex: 1, minWidth: 0 }}>
        <b>{it.removes ? `Forget: ${spelled(memory.about)}` : spelled(memory.about)}</b>
        {it.replaces && it.replaces !== memory.about && <p className="rf-was">In place of: {spelled(it.replaces)}</p>}
        {memory.details && <Rich text={noted(memory.details)} />}
        {it.why && <p>{spelled(sentence(it.why))}</p>}
        <small>{askedOf(it, desk)}{memory.cwd ? `, for ${spelled(desk.nameOf(memory.cwd))}` : ", for every project"}</small>
      </div>
      <button type="button" className="ch lt" onClick={once(() => void all.settle(it, false))}>Decline</button>
      <button type="button" className="ch go" onClick={once(() => void all.settle(it, true))}>Approve</button>
    </div>
  );
}

function One({ it, all, desk, place }: { it: Servo.OwnMemory; all: Model; desk: Desk; place: Place }) {
  const [isOpen, setOpen] = useState(false);
  const to = it.cwd ? null : place.folder;
  const act = (name: string, icon: React.ComponentProps<typeof Ui>["of"], does: () => void) => (
    <button type="button" className="tx" onClick={once(does)}><Ui of={icon} size={15} color="var(--dim)" />{name}</button>
  );
  return (
    <div className={`mrow rf-mem ${isOpen ? "on" : ""}`}>
      <button type="button" className="mbt" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}>
        <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span><span style={{ flex: 1, minWidth: 0 }}>{spelled(it.about)}</span>{it.important && <span className="sm2">Important</span>}
      </button>
      <div className={`grow ${isOpen ? "on" : ""}`} inert={!isOpen}>
        <div>
          <div className="mdt">
            {it.details && <Rich text={noted(it.details)} />}
            <div className="mac">
              {act("Edit…", "pencil", () => all.edits(it))}
              {act(it.important ? "Not important" : "Important", it.important ? "pin-off" : "pin", () => void all.mark(it))}
              {it.cwd ? act("Move to every project", "folder", () => void all.move(it, null)) : to && act(`Move to ${spelled(desk.nameOf(to))}`, "folder", () => void all.move(it, to))}
              {act("Remove", "trash", () => void all.remove(it))}
              <span className="sm2">{savedOf(it, desk)}</span>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

function Edit({ it, all }: { it: Servo.OwnMemory; all: Model }) {
  const [about, setAbout] = useState(it.about);
  const [details, setDetails] = useState(it.details ?? "");
  const close = () => all.edits(null);
  const canSave = !!about.trim() && (about !== it.about || details !== (it.details ?? ""));
  const save = () => {
    if (canSave) void all.save(it, about.trim(), details.trim()).then((is) => is && close());
  };
  const keys = (event: React.KeyboardEvent) => event.key === "Enter" && isCommand(event) && save();
  return (
    <Dialog title="Edit memory" width={560} close={close}>
      <div className="fl-form">
        <label className="fl-big"><span className="gl1">What to remember</span><textarea className="well garea" rows={2} data-first value={about} onChange={(event) => setAbout(event.target.value.replaceAll("\n", " "))} onKeyDown={keys} /></label>
        <label className="fl-big"><span className="gl1">More about it</span><textarea className="well garea" rows={4} placeholder="Why it is so, or when it matters" value={details} onChange={(event) => setDetails(event.target.value)} onKeyDown={keys} /></label>
        <div className="sbtns"><button type="button" className="ch lt" onClick={close}>Cancel</button><button type="button" className="ch go" disabled={!canSave} onClick={once(save)}>Save</button></div>
      </div>
    </Dialog>
  );
}
