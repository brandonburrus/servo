import type * as Servo from "servo-protocol";
import { useEffect } from "react";
import type { Desk } from "../model/desk";
import { titleOf } from "../model/automations";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { typedIn } from "../model/rows";
import { moment, sentence } from "../model/words";
import { Icon, Ui } from "./icons";
import { Pane } from "./Parts";
import { Rich } from "./Rich";

/** Says that an automation started the session, not the owner, and what it asked for. It leads to the automation. */
export function FromAutomation({ desk, place, id, task }: { desk: Desk; place: Place; id: string; task: Servo.UserBlock & Servo.BlockCommon | null }) {
  useStore(desk.automations);
  const row = desk.row(id);
  const isOne = row?.source === "automation";
  // Reading it while the page is drawn would change what is drawn.
  useEffect(() => {
    if (isOne) desk.automations.origin(id);
  }, [desk, id, isOne]);
  const { run: from, item } = (isOne && desk.automations.known(id)) || {};
  if (!row || !isOne) return null;
  const it = from ? desk.automations.find(from.name) : null;
  const isGitHub = /github/iu.test(from?.trigger ?? "");
  const about = [item && <b key="item">{spelled(item)}</b>, from?.trigger && <span key="by">{item ? " " : ""}{spelled(sentence(`it was started by ${from.trigger}`))}.</span>].filter(Boolean);
  return (
    <section className="at-from" aria-label="Started by an automation">
      <button type="button" className="at-fh" disabled={!it} onClick={() => from && place.toPage({ is: "automations", name: from.name })}>
        <span className="at-ic"><Ui of="alarm-clock" size={15} /></span><span>Started by</span><b className="cut">{it ? titleOf(it) : from ? spelled(from.name) : "an automation"}</b>
        <span style={{ flex: 1 }} /><span className="sm2">{moment(row.created_at)}</span>{it && <Icon of="CHEV" />}
      </button>
      {(isGitHub || about.length > 0) && (
        <div>
          {isGitHub && <p className="at-src"><Ui of="git-pull-request" size={14} color="var(--ok)" /><span>From GitHub, not from you</span></p>}
          {about.length > 0 && <p className="at-item">{about}</p>}
        </div>
      )}
      {task && <div className="at-task" data-b={task.order}><Pane most={240} label="What it asked for"><div><Rich text={typedIn(task.message)} /></div></Pane></div>}
    </section>
  );
}
