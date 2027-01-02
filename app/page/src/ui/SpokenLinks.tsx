import { type ReactNode, createContext, useContext, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import type * as Servo from "servo-protocol";
import type { Conversation } from "../model/conversation";
import { placed } from "../model/mention";
import { type Place, placeIn } from "../model/spoken";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { HERE } from "../model/system";
import { ago } from "../model/words";
import { lookOf } from "../model/pulls";
import { Ui } from "./icons";
import { CardAt, tips as cards } from "./LinkCard";
import { iconsOf, tips } from "./Mention";
import { Changed, PullsNear } from "./PullLinks";
import { OpenLink } from "./Rich";

/** Files, commits, and branches that a reply names. What Servo does not know stays the text that it was. */

/** What tells files with one name apart in a reply, by the path as it is written there. */
export const Twins = createContext<ReadonlyMap<string, string>>(new Map());

const nothing = () => () => {};
/** What `name` is in the project of the conversation around this. Nothing outside of one, and until Servo said it. */
export function useSpoken(name: string | null): Servo.Named | null {
  const spoken = useContext(PullsNear)?.at.spoken ?? null;
  const age = useSyncExternalStore(spoken?.subscribe ?? nothing, () => spoken?.age ?? 0);
  useLayoutEffect(() => {
    if (name) spoken?.ask(name);
  }, [spoken, name, age]);
  return useSyncExternalStore(spoken?.subscribe ?? nothing, () => (name && spoken?.of(name)) || null);
}

/** Whether the search in the conversation is for something in `text`, which is then shown as it was written. */
function useIsFound(text: string): boolean {
  const find = useContext(PullsNear)!.at.find;
  return useSyncExternalStore(find.subscribe, () => find.isOpen && !!find.pattern && text.search(find.pattern) >= 0);
}

/** Show the file at `path` of the project in the side panel, at its lines. */
export const opens = (at: Conversation, path: string, lines: Place["lines"], isFolder = false) =>
  at.opens({ path: at.spoken.whole(path), lines, isFolder, name: baseOf(path), tip: path });

const baseOf = (path: string) => path.replace(/\/+$/, "").replace(/^.*\//, "");

/** `text` as what it names. `words` are shown in the place of a name of its own, and `children` while it is nothing that Servo knows. */
export function SpokenRef({ text, name, words, children }: { text: string; name: string; words?: ReactNode; children: ReactNode }) {
  const thing = useSpoken(name)?.thing;
  switch (thing?.is) {
    case "file": case "folder": return <FileRef path={thing.path} isFolder={thing.is === "folder"} text={text} words={words} />;
    case "commit": return <CommitRef it={thing} words={words} />;
    case "branch": return <BranchRef name={name} it={thing} words={words} />;
    default: return children;
  }
}

function FileRef({ path, isFolder, text, words }: { path: string; isFolder: boolean; text: string; words: ReactNode }) {
  const { at } = useContext(PullsNear)!;
  const { path: said, lines } = placeIn(text);
  const folder = useContext(Twins).get(said);
  const own = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => () => tips.hide(), []);
  const name = baseOf(path);
  const isFound = useIsFound(text);
  return (
    <button
      ref={own} type="button" className={`at fm ${isFolder ? "fd" : ""}`} aria-label={`Show ${spelled(placed(path, lines))}`}
      style={Object.fromEntries(iconsOf({ isFolder, path, lines, name, tip: "" }))}
      onMouseEnter={(event) => tips.show(event.currentTarget, placed(path, lines))} onMouseLeave={() => tips.hide()}
      onClick={() => {
        tips.hide();
        opens(at, path, lines, isFolder);
      }}
    >
      {isFolder && <Ui of="folder" />}
      {words ?? (isFound ? spelled(text) : <>{folder && <span className="fdir">{spelled(folder)}/</span>}{spelled(name)}{lines && <span className="fln">:{lines[0]}{lines[1] > lines[0] && `-${lines[1]}`}</span>}</>)}
    </button>
  );
}

function CommitRef({ it, words }: { it: Servo.NamedCommit; words: ReactNode }) {
  const { at } = useContext(PullsNear)!;
  useLayoutEffect(() => () => cards.leaves(it), [it]);
  return (
    <button
      type="button" className="lkp" aria-label={`Commit ${it.id.slice(0, 7)}, ${spelled(it.title)}`}
      onMouseEnter={({ currentTarget }) => cards.enter({ it: currentTarget, of: it, draw: () => <CommitCard it={currentTarget} commit={it} /> })}
      onMouseLeave={cards.leave}
      onClick={() => {
        cards.hide();
        at.showsCommit(it.id);
      }}
    >
      <Ui of="git-commit-horizontal" size={16} color="var(--dim)" /><span className="lkt">{words ?? <span className="lksha">{it.id.slice(0, 7)}</span>}</span>
    </button>
  );
}

const sinceOf = (at: string) => {
  const since = ago(Date.parse(at));
  return since === "now" ? "just now" : `${since} ago`;
};

const CommitCard = ({ it, commit }: { it: Element; commit: Servo.NamedCommit }) => (
  <CardAt it={it} label="About this commit">
    <b>{spelled(commit.title)}</b>
    <p>{spelled(commit.author)}, {sinceOf(commit.at)}</p>
    {commit.changed && (
      <dl>
        <div><dt>Changes</dt><dd><span>{commit.changed.files === 1 ? "1 file" : `${commit.changed.files.toLocaleString()} files`}</span><span className="lkq"><Changed of={commit.changed} /></span></dd></div>
      </dl>
    )}
    <small className="cut lksha">{commit.id}</small>
  </CardAt>
);

/** Where GitHub shows the branch `name`, when it has it. */
const addressOf = (name: string, it: Servo.NamedBranch, at: Conversation) =>
  (it.pushed && at.repository.name ? `https://github.com/${at.repository.name}/tree/${name.split("/").map(encodeURIComponent).join("/")}` : null);

function BranchRef({ name, it, words }: { name: string; it: Servo.NamedBranch; words: ReactNode }) {
  const { at } = useContext(PullsNear)!;
  const openLink = useContext(OpenLink);
  const pull = useStore(at.repository).ofWork([name]);
  const url = addressOf(name, it, at);
  useLayoutEffect(() => () => cards.leaves(it), [it]);
  const drawn = <><Ui of="git-branch" size={16} color="var(--dim)" /><span className="lkt">{words ?? spelled(name)}</span></>;
  const hover = {
    onMouseEnter: ({ currentTarget }: React.MouseEvent) => cards.enter({ it: currentTarget, of: it, draw: () => <BranchCard it={currentTarget} name={name} branch={it} at={at} /> }),
    onMouseLeave: cards.leave,
  };
  // One that is only here has nothing to open.
  if (!pull && !url) return <span className="lkp nop" {...hover}>{drawn}</span>;
  return (
    <button
      type="button" className="lkp" aria-label={`Branch ${spelled(name)}`} {...hover}
      onClick={() => {
        cards.hide();
        if (pull) at.showsPull(pull.number);
        else openLink(url!);
      }}
    >
      {drawn}
    </button>
  );
}

function BranchCard({ it, name, branch, at }: { it: Element; name: string; branch: Servo.NamedBranch; at: Conversation }) {
  const pull = useStore(at.repository).ofWork([name]);
  const look = pull && lookOf(pull.state);
  return (
    <CardAt it={it} label="About this branch">
      <b>{spelled(name)}</b>
      <dl>
        <div><dt>Latest</dt><dd><span className="cut">{spelled(branch.title)}</span></dd></div>
        <div><dt>From</dt><dd>{sinceOf(branch.at)}</dd></div>
        {pull && look && <div><dt>Pull</dt><dd><Ui of={look.icon} size={16} color={look.color} /><span className="cut">#{pull.number} {spelled(pull.title)}</span></dd></div>}
      </dl>
      <small>{branch.current ? "This session works on it" : !branch.local ? `Not on ${HERE} yet` : branch.pushed ? "Here and on the remote" : `Only on ${HERE}`}</small>
    </CardAt>
  );
}
