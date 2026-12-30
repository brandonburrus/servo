import type { Conversation } from "../model/conversation";
import { type Request, type ToFix, placeOf, plainOf, titleOf } from "../model/fixes";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { FileIcon } from "./FileIcon";
import { Icon, Ui } from "./icons";
import { useCopy } from "./Parts";

function Row({ it }: { it: ToFix }) {
  if (it.is === "comment") {
    const { path, author, text } = it.remark;
    return (
      <>
        <span className="fxi"><FileIcon path={path} size={16} /></span>
        <span className="fxt">
          <span className="fxl"><b className="cut">{spelled(placeOf(it.remark))}</b>{author && <span className="cut">{spelled(author)}</span>}</span>
          {text && <span className="fxp">{spelled(text)}</span>}
        </span>
      </>
    );
  }
  const isCheck = it.is === "check";
  return (
    <>
      <span className="fxi" style={{ color: "var(--err)" }}><Icon of="CROSS" /></span>
      <span className="fxt">
        <span className="fxl own"><b className="cut">{isCheck ? spelled(it.name) : "Conflicts"}</b></span>
        <span className="fxp">{!isCheck ? `With ${spelled(it.base)}` : it.took ? `Failed after ${spelled(it.took)}` : "Failed"}</span>
      </span>
    </>
  );
}

/** The message that `Ask to fix` sent: the owner's, and it shows what it is about. */
export function FixCard({ request, at, order, undo }: { request: Request; at: Conversation; order?: number; undo?: (() => void) | undefined }) {
  const canOpen = useStore(at.repository).isShown;
  const [isDone, copy] = useCopy(() => plainOf(request));
  const { pull, all } = request;
  const title = titleOf(request);
  return (
    <div className="mew" data-b={order}>
      <span className="mact">
        {undo && <button type="button" className="ib sm" data-tip="Undo from here" aria-label="Undo from here" title="Undo from here" onClick={undo}><Icon of="UNDO" /></button>}
        <button type="button" className="ib sm" data-tip="Copy" aria-label="Copy the message" onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button>
      </span>
      <section className="fxm" aria-label={title}>
        <header>
          <Ui of="git-pull-request-arrow" size={15} />
          <b className="cut">{title}</b>
          <button type="button" className="fxn" title="Open the pull request" disabled={!canOpen} onClick={() => at.opensToFix(pull, null)}>#{pull}</button>
        </header>
        {all.map((it, n) => (
          <button key={n} type="button" className="fxr" title="Open it in the pull request" disabled={!canOpen} onClick={() => at.opensToFix(pull, it)}><Row it={it} /></button>
        ))}
      </section>
    </div>
  );
}

/** Such a message in the line of those that wait. */
export const FixWaits = ({ request }: { request: Request }) => (
  <span className="fxq"><Ui of="git-pull-request-arrow" size={14} /><span className="cut">{titleOf(request)}</span><span className="fxn">#{request.pull}</span></span>
);
