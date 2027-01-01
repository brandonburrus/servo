import type * as Servo from "servo-protocol";
import { type ReactNode, createContext, useContext, useEffect, useMemo } from "react";
import type { Remark } from "../model/attach";
import { colored } from "../model/colors";
import type { Conversation } from "../model/conversation";
import { languageOf } from "../model/diff";
import { Faces } from "../model/faces";
import type { Request } from "../model/fixes";
import { type PullMark, type Thread, type Tone, codeOf, countOf, isOpen, lookOf, named } from "../model/pulls";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { ago } from "../model/words";
import { FileIcon } from "./FileIcon";
import { Icon, Ui } from "./icons";
import { OpenLink, Rich } from "./Rich";

/** What the pages of a pull request are made of. */

const TONES: Record<Tone, [name: string, icon: ReactNode, color?: string]> = {
  ok: ["Passed", <Icon of="CHECK" />, "var(--ok)"], bad: ["Failed", <Icon of="CROSS" />], live: ["Running", <Ui of="circle-play" size={14} />, "var(--need)"], wait: ["Waiting", <Ui of="clock" size={14} />, "var(--dim)"],
};
export function Stands({ is, name }: { is: Tone; name?: string }) {
  const [own, icon, color] = TONES[is];
  return <span className="mk1" role="img" aria-label={name ?? own} style={color ? { color } : {}}>{icon}</span>;
}

/** The icon of a pull request in the color of its state. */
export function PullIcon({ of, isMerging = false, size = 16 }: { of: Pick<PullMark, "state" | "number">; isMerging?: boolean; size?: number }) {
  const { icon, color, name } = lookOf(of.state, isMerging);
  const label = `Pull request ${of.number}, ${name.toLowerCase().replace("auto-merge", "Auto-Merge")}`;
  return <span role="img" aria-label={label} title={label} style={{ display: "flex", color }}><Ui of={icon} size={size} /></span>;
}

/** How many checks are done while some still run, and how many there are after that. */
export const checkCount = (of: Servo.PullChecks) => {
  const { all, done } = countOf(of);
  return of.running ? `${done}/${all}` : `${all}`;
};

export const When = ({ at }: { at: string | number | null | undefined }) => {
  const time = typeof at === "number" ? at : Date.parse(at ?? "");
  if (!Number.isFinite(time) || !time) return null;
  const since = ago(time);
  return <span className="sm2" style={{ marginLeft: 3 }} title={new Date(time).toLocaleString()}>{since === "now" ? "just now" : `${since} ago`}</span>;
};

/** Whose pictures are drawn: those of the repository in view. */
export const FacesOf = createContext(new Faces(() => Promise.resolve({})));
/** The picture of somebody, its shape while it is read, or their first letter when there is none. */
export function Face({ who }: { who: string | null | undefined }) {
  const faces = useStore(useContext(FacesOf));
  const url = who ? faces.of(who) : null;
  useEffect(() => {
    if (who) faces.want(who);
  }, [faces, who]);
  if (url === undefined) return <span className="av is-coming" aria-hidden="true"><span className="soon"><span className="sk"><i /></span></span></span>;
  return <span className="av" aria-hidden="true">{url ? <img src={url} alt="" draggable={false} onError={() => faces.isBroken(who!)} /> : (who ?? "?").slice(0, 1).toUpperCase()}</span>;
}
export const nameOf = (who: string | null | undefined, me: string | null) => {
  const name = who ? named(who, me) : "Somebody";
  return name === "you" ? "You" : name;
};

/** What somebody wrote, with a link to the rest of a long text. */
export function Said({ text, isCut, url }: { text: string; isCut: boolean; url: string }) {
  const open = useContext(OpenLink);
  if (!text.trim()) return null;
  return (
    <div className="said1">
      <Rich text={text} />
      {isCut && <button type="button" className="tx" style={{ marginLeft: -8 }} onClick={() => open(url)}>The rest is on GitHub<Icon of="OUT" /></button>}
    </div>
  );
}

/** What of a comment goes beside the message, so that it never reads as the owner's words. */
export const remarkOf = (pull: number, { place, first, replies }: Thread): Remark => ({
  pull, path: place.path, first: place.start ?? place.end ?? 1, last: place.end ?? place.start ?? 1, code: place.code,
  ...(first.author ? { author: first.author } : {}),
  text: [first.text.text, ...replies.map((it) => `${it.author ?? "Somebody"} answered: ${it.text.text}`)].join("\n\n"),
});

/** The request about what reviewers wrote. */
export const askAbout = (pull: number, threads: Thread[]): Request => ({ pull, all: threads.map((it) => ({ is: "comment", remark: remarkOf(pull, it) })) });

/** Sends the request right away, once until Servo is done with it. */
export function AskToFix({ at, ask, isPlain = false, name = "Ask to fix" }: { at: Conversation; ask: Request; isPlain?: boolean; name?: string }) {
  const isAsked = useStore(at).hasAsked(ask);
  return <button type="button" className={isPlain ? "tx tink" : "ch sml"} disabled={isAsked} onClick={() => at.asksToFix(ask)}>{isAsked ? "Asked" : name}</button>;
}

const lines = ({ start, end }: Servo.CommentPlace) => {
  const [from, to] = [start ?? end, end ?? start];
  return from == null ? "" : from === to ? `line ${to}` : `lines ${from}–${to}`;
};

/** One comment on code with the lines it is about, and its replies. */
export function ThreadCard({ thread, me, url, go, fix }: { thread: Thread; me: string | null; url: string; go?: (() => void) | undefined; fix?: ReactNode }) {
  const { place, first, replies } = thread;
  const code = useMemo(() => codeOf(place), [place]);
  const words = useMemo(() => colored(code.map((it) => it.text).join("\n"), languageOf(place.path)), [code, place.path]);
  const says = place.resolved ? "resolved" : place.outdated ? "changed since" : lines(place);
  return (
    <section className="rvt" aria-label={`Comment on ${spelled(place.path)}`}>
      <div className="rvf">
        <button type="button" className="rvn" disabled={!go} onClick={go} title={go ? "Show in Files changed" : place.path}>
          <FileIcon path={place.path} size={15} /><span className="cut">{spelled(place.path.split("/").at(-1)!)}</span><span className="sm2">{says}</span>
        </button>
        {isOpen(thread) && fix}
      </div>
      {code.length > 0 && (
        <div className="rvc">
          {code.map((it, n) => (
            <div key={n} className={`ln wrap ${it.side === "+" ? "a" : it.side === "-" ? "d" : ""} ${it.isIt ? "hit1" : ""}`}>
              <span className="n">{it.n}</span><span className="k">{it.side === "-" ? "−" : it.side}</span>
              <span className="cut" style={{ whiteSpace: "pre" }}>{(words[n] ?? []).map((one, at) => <span key={at} style={one.color ? { color: `var(${one.color})` } : {}}>{spelled(one.text)}</span>)}</span>
            </div>
          ))}
        </div>
      )}
      <Said text={first.text.text} isCut={!!first.text.cut} url={url} />
      {replies.map((it, n) => (
        <div key={n} className="rpl"><b>{nameOf(it.author, me)}</b><When at={it.at} /><Said text={it.text.text} isCut={!!it.text.cut} url={url} /></div>
      ))}
    </section>
  );
}

/** The comments that stand under a line of the code. */
export function Notes({ threads, me, url, fix }: { threads: Thread[]; me: string | null; url: string; fix?: ((it: Thread) => ReactNode) | undefined }) {
  return threads.map((it) => (
    <div key={it.id} className="rnote" role="note" aria-label={`Comment by ${nameOf(it.first.author, me)}`}>
      <Face who={it.first.author} />
      <div style={{ flex: 1, minWidth: 0 }}>
        <b>{nameOf(it.first.author, me)}</b><When at={it.first.at} />
        <Said text={it.first.text.text} isCut={!!it.first.text.cut} url={url} />
        {it.replies.map((one, n) => <div key={n} className="rpl"><b>{nameOf(one.author, me)}</b><When at={one.at} /><Said text={one.text.text} isCut={!!one.text.cut} url={url} /></div>)}
      </div>
      {fix?.(it)}
    </div>
  ));
}

