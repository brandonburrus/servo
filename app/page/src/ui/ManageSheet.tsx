import type * as Servo from "servo-protocol";
import type { Desk } from "../model/desk";
import type { DeleteSheet, ExportSheet, Manage } from "../model/manage";
import { short, spelled } from "../model/seen";
import { CHATS } from "../model/sidebar";
import { useStore } from "../model/store";
import { cost, sized, told } from "../model/words";
import { countOf } from "./About";
import { Bar, Coming } from "./Coming";
import { Dialog, Fact } from "./Dialog";

/** What the owner is asked before sessions are saved elsewhere or deleted. */
export function ManageSheet({ desk }: { desk: Desk }) {
  const manage = useStore(desk.manage);
  const { sheet } = manage;
  if (!sheet) return null;
  return sheet.is === "export" ? <Export key="export" sheet={sheet} desk={desk} manage={manage} /> : <Delete key="delete" sheet={sheet} desk={desk} manage={manage} />;
}

const nameOf = (desk: Desk, id: string) => spelled(desk.item(id)?.name ?? "New session");

const FORMATS = [["markdown", "Markdown", "To read and share"], ["json", "JSON", "Every event, for scripts"]] as const;

function Export({ sheet, desk, manage }: { sheet: ExportSheet; desk: Desk; manage: Manage }) {
  const { ids, format, thinking } = sheet;
  const title = ids.length === 1 ? `Export “${nameOf(desk, ids[0]!)}”` : `Export ${ids.length} sessions`;
  const move = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (!/^Arrow(Up|Down|Left|Right)$/.test(event.key)) return;
    event.preventDefault();
    const next = format === "markdown" ? 1 : 0;
    manage.shape({ format: FORMATS[next]![0] });
    (event.currentTarget.children[next] as HTMLElement).focus();
  };
  return (
    <Dialog title={title} width={560} close={() => manage.shut()}>
      <div role="radiogroup" aria-label="Format" onKeyDown={move} style={{ display: "flex", flexDirection: "column", gap: 2, margin: "0 -4px" }}>
        {FORMATS.map(([id, name, about]) => (
          <button
            key={id} type="button" className="row big hi" role="radio" aria-checked={id === format} tabIndex={id === format ? 0 : -1}
            {...(id === format ? { "data-first": "" } : {})} onClick={() => manage.shape({ format: id })}
          >
            <span className={`rad ${id === format ? "on" : ""}`} />
            <span style={{ flex: 1 }}><span className="gl1">{name}</span><span className="gl2">{about}</span></span>
          </button>
        ))}
      </div>
      {format === "markdown" && (
        <div className="card2">
          <div className="srow">
            <span style={{ flex: 1, fontSize: 14 }}>Include its thinking</span>
            <button type="button" role="switch" className={`sw2 ${thinking ? "on" : ""}`} aria-checked={thinking} aria-label="Include its thinking" onClick={() => manage.shape({ thinking: !thinking })}><i /></button>
          </div>
        </div>
      )}
      <div className="sbtns">
        <span className="snote">Keys that Servo knows are taken out. Look for others before you share it.</span>
        <button type="button" className="ch lt" onClick={() => manage.shut()}>Cancel</button>
        <button type="button" className="ch go" onClick={() => void manage.save()}>Save…</button>
      </div>
    </Dialog>
  );
}

function Delete({ sheet, desk, manage }: { sheet: DeleteSheet; desk: Desk; manage: Manage }) {
  const { ids, all, problem, isBusy } = sheet;
  const isOne = ids.length === 1;
  const sum = (of: "messages" | "agents" | "bytes") => (all ?? []).reduce((n, it) => n + it[of], 0);
  const what = [countOf(sum("messages"), "message"), sum("agents") && countOf(sum("agents"), "agent")].filter(Boolean).join(" and ");
  const only = (all ?? []).filter((it) => it.only_copy);
  const stays = [...new Map((all ?? []).flatMap((it) => it.stays).map((it) => [`${it.what} ${it.place ?? ""}`, it])).values()];
  const chats = ids.filter((id) => desk.item(id)?.root === CHATS).length;
  const files = !chats ? "Your files stay as they are. " : isOne ? "The files it made are deleted with it. " : "The files that chats made are deleted with them. ";
  const browsers = sheet.browsers.length === 1 ? `Clear the browser of ${desk.nameOf(sheet.browsers[0]!.project)} too` : `Clear the browsers of ${sheet.browsers.length} projects too`;
  return (
    <Dialog title={isOne ? `Delete “${nameOf(desk, ids[0]!)}”?` : `Delete ${ids.length} sessions?`} width={560} close={() => manage.shut()}>
      {only.length > 0 && (
        <p className="only" role="alert">
          {isOne ? "It has the only copy of work that is not in your files." : `${only.map((it) => `“${spelled(it.title ?? "New session")}”`).join(", ")} ${only.length === 1 ? "has" : "have"} the only copy of work that is not in your files.`}
        </p>
      )}
      <div className="card2" aria-busy={!all}>
        <Fact name={isOne ? "Conversation" : "Conversations"} help={isOne ? (all ? what : <Counted w={120} />) : ids.map((id) => nameOf(desk, id)).join(", ")} value={all ? sized(sum("bytes")) : <Counted w={48} />} />
        <Fact name={isOne ? "What it cost" : "What they cost"} help={isOne ? "It no longer counts in Cost" : "They no longer count in Cost"} value={!all ? <Counted w={40} /> : sheet.cost === null ? "Unknown" : cost(sheet.cost)} />
      </div>
      {sheet.browsers.length > 0 && (
        <div className="card2">
          <div className="srow">
            <span style={{ flex: 1, minWidth: 0 }}>
              <span className="gl1">{browsers}</span>
              <span className="gl2 lines3">{held(sheet.browsers)}</span>
            </span>
            <button type="button" role="switch" className={`sw2 ${sheet.clears ? "on" : ""}`} aria-checked={sheet.clears} aria-label={browsers} disabled={isBusy} onClick={() => manage.clearsToo(!sheet.clears)}><i /></button>
          </div>
        </div>
      )}
      {(stays.length > 1 || stays[0]?.place) && (
        <div>
          <h3 className="gh">Stays</h3>
          <div className="card2">{stays.map((it, n) => <Fact key={n} name={spelled(it.what)} help={it.place ? short(it.place) : ""} value="" />)}</div>
        </div>
      )}
      {problem && <p className="serr" role="alert">{told(problem)}</p>}
      <div className="sbtns">
        <span className="snote">{stays.length === 1 && !stays[0]!.place ? `${spelled(stays[0]!.what)} stays. ` : stays.length && !chats ? "" : files}This can’t be undone.</span>
        <button type="button" className="ch lt" data-first="" onClick={() => manage.shut()}>Cancel</button>
        <button type="button" className="ch del" disabled={!all || isBusy} onClick={() => void manage.reallyDelete()}>{isBusy ? "Deleting…" : "Delete"}</button>
      </div>
    </Dialog>
  );
}

/** What goes with the browsers of projects. */
function held(all: Servo.BrowserProject[]): string {
  const sites = new Set(all.flatMap((it) => it.cookies ?? [])).size;
  const bytes = sized(all.reduce((n, it) => n + it.bytes, 0));
  const has = `${all.length === 1 ? "This is its last session" : "These are their last sessions"}. It holds ${bytes}`;
  return sites ? `${has}, with the cookies of ${countOf(sites, "site")}.` : `${has}.`;
}

const Counted = ({ w }: { w: number }) => <Coming label="Counting" className="skc1"><Bar w={w} h={8} /></Coming>;
