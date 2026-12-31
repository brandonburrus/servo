import { useState } from "react";
import type { Asking, OwnWidgets } from "../model/own-widgets";
import { linesOfPage } from "../model/ask";
import { spelled } from "../model/seen";
import { told } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Dialog } from "./Dialog";
import { Ui } from "./icons";
import { Pane } from "./Parts";
import { QuestionLines } from "./QuestionLines";

/** What the settings ask about a widget: whether it may be on, and whether to delete it. */
export function WidgetDialogs({ widgets }: { widgets: OwnWidgets }) {
  const { asking } = widgets;
  if (!asking) return null;
  return asking.is === "remove" ? <Remove widgets={widgets} asking={asking} /> : <Look key={asking.name} widgets={widgets} asking={asking} />;
}
type Of<K extends Asking["is"]> = Extract<Asking, { is: K }>;

const Wrong = ({ says }: { says: string }) => (
  <p className="serr" role="alert" style={{ display: "flex", gap: 9 }}>
    <span style={{ display: "flex", height: 19, alignItems: "center" }}><Ui of="triangle-alert" size={15} /></span><span>{says}</span>
  </p>
);

function Remove({ widgets, asking: { name, problem, isBusy } }: { widgets: OwnWidgets; asking: Of<"remove"> }) {
  const close = () => widgets.close();
  return (
    <Dialog title={`Remove ${spelled(name)}?`} width={440} close={close}>
      <p className="wgp">Its program and everything that it saved are deleted. This can’t be undone.</p>
      {problem && <Wrong says={told(problem)} />}
      <div className="sbtns">
        <button type="button" className="ch lt" data-first="" onClick={close}>Cancel</button>
        <button type="button" className="ch del" disabled={isBusy} onClick={() => void widgets.remove()}>Remove</button>
      </div>
    </Dialog>
  );
}

function Look({ widgets, asking: { name, offer, problem, isBusy } }: { widgets: OwnWidgets; asking: Of<"look"> }) {
  const [isProgram, setProgram] = useState(false);
  const close = () => widgets.close();
  const lines = offer && linesOfPage(offer);
  return (
    <Dialog title={spelled(offer?.title ?? `Turn on ${name}?`)} width={offer?.is_private ? 640 : 560} close={close}>
      {!offer ? !problem && (
        <Coming label="Trying the widget" className="wgc"><Bar w="100%" h={36} r={18} /><Bar w="70%" /><Bar w="55%" /><Bar w="62%" /></Coming>
      )
      : lines === null ? <Wrong says="This app is too old to show all of it. Use a terminal to turn it on." />
      : isProgram ? <div className="paper cmdp"><Pane most={320} isCommand label="The program"><code>{lines}</code></Pane></div>
      : <QuestionLines lines={offer.lines} />}
      {problem && <Wrong says={told(problem)} />}
      <div className="sbtns wgas">
        <button type="button" className="ch lt" data-first="" style={{ marginRight: "auto" }} onClick={close}>{offer && lines !== null ? "Keep it off" : "Close"}</button>
        {offer && lines !== null && (
          <>
            <button type="button" className="ch lt" onClick={() => setProgram(!isProgram)}>{isProgram ? "Back" : offer.is_changed ? "Show the changes" : "Show the program"}</button>
            {offer.is_private && <button type="button" className="ch lt" disabled={isBusy} onClick={() => void widgets.turnOn(true)}>Turn it on without your messages</button>}
            <button type="button" className="ch go" disabled={isBusy} onClick={() => void widgets.turnOn(false)}>Turn it on</button>
          </>
        )}
      </div>
    </Dialog>
  );
}
