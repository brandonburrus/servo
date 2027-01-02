import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type * as Servo from "servo-protocol";
import type { Conversation } from "../model/conversation";
import type { Dictation, Hearer, Level } from "../model/dictation";
import type { Host } from "../model/host";
import { isKeyOf, withHint } from "../model/keys";
import { useStore } from "../model/store";
import { HERE, isMac } from "../model/system";
import * as Words from "../model/words";
import { Dialog, Fact } from "./Dialog";
import type { FieldHandle } from "./Field";
import { Ui } from "./icons";
import { Told } from "./Told";

/** What the message field of `at` does with a recording. Each conversation has its own. */
export function useDictation(at: Conversation, dictation: Dictation, field: React.RefObject<FieldHandle | null>, isCovered: boolean) {
  /** Whether the text changes because of what was said. */
  const isSaying = useRef(false);
  const hearer = useRef<Hearer>(null);
  hearer.current ??= hearerIn(at, field, isSaying);
  // Before the field takes the text of another conversation. What was said before that still belongs to this one.
  useLayoutEffect(() => {
    const mine = hearer.current = hearerIn(at, field, isSaying);
    return () => {
      const place = field.current?.spokenTo() ?? at.draft.length;
      dictation.hands(mine, hearerBehind(at, place));
      field.current?.leavesSpeech();
    };
  }, [at]);
  const isAsked = !!dictation.asks, isOn = dictation.isOn;
  const wasAsked = useRef(false);
  // Enter and Escape are for the recording, also when it began in the dialog, which had the focus.
  useEffect(() => {
    if (isOn || (wasAsked.current && !isAsked)) field.current?.focus();
    wasAsked.current = isAsked;
  }, [isOn, isAsked]);
  // Nobody sees that the microphone is on.
  useEffect(() => {
    if (isCovered) dictation.stop();
  }, [isCovered, isOn]);
  const press = useCallback((isHeld = false) => {
    dictation.press(hearer.current!, isHeld);
  }, [dictation]);
  return { isSaying, press };
}

function hearerIn(at: Conversation, field: React.RefObject<FieldHandle | null>, isSaying: React.RefObject<boolean>): Hearer {
  const does = <T,>(it: () => T): T => {
    isSaying.current = true;
    try {
      return it();
    } finally {
      isSaying.current = false;
    }
  };
  return {
    begins: () => field.current?.beginsSpeech(at.draft),
    says: (settled, pending) => does(() => field.current?.says(settled, pending) ?? false),
    ends: (keeps) => does(() => field.current?.endsSpeech(keeps)),
    tells: (problem, settings) => at.say(problem, settings),
  };
}

/** Takes the last words of a recording whose conversation is not shown any more. */
function hearerBehind(at: Conversation, place: number): Hearer {
  return {
    begins() {},
    says(settled) {
      const before = at.draft.slice(0, place);
      const words = settled.replace(/\s+/g, " ");
      const said = /(^|\s)$/.test(before) ? words.trimStart() : words && !words.startsWith(" ") ? ` ${words}` : words;
      if (said) at.write(before + said + at.draft.slice(place), "pasted");
      place += said.length;
      return true;
    },
    ends() {},
    tells: (problem, settings) => at.say(problem, settings),
  };
}

/** Five bars, where those in the middle move the most. */
const BARS = [0.55, 0.8, 1, 0.75, 0.5];

/** The microphone in the message field, and beside it how loud and how long it is while it is on. */
export function Microphone({ dictation, press, isEmpty }: { dictation: Dictation; press: (isHeld?: boolean) => void; isEmpty: boolean }) {
  const { phase, isThere, holds, far, isLoading } = useStore(dictation);
  const button = useRef<HTMLButtonElement>(null);
  const isDown = useRef(false);
  const isListening = phase === "starts" || phase === "listens";
  useEffect(() => {
    /** The dialogs and the owner's shells have their own use for a key. */
    const isMine = (event: KeyboardEvent) =>
      isKeyOf("dictate", event)
      && !(event.target as Element).closest?.(".tscr,dialog") && !document.querySelector("dialog[open]") && !button.current!.closest("[inert]");
    const down = (event: KeyboardEvent) => {
      if (!dictation.isThere || !isMine(event)) return;
      // The editor would swap two letters.
      event.preventDefault();
      event.stopPropagation();
      code = event.code;
      if (!event.repeat) press(true);
    };
    // Whichever of them is let go first, the shortcut is not held any more. macOS only tells of `⌘` when a letter is let go with it.
    let code = "";
    const up = (event: KeyboardEvent) => (["Control", "Alt", "Shift", "Meta"].includes(event.key) || event.code === code) && dictation.release();
    const gone = () => dictation.release();
    // Nobody sees that the microphone is on.
    const hides = () => document.hidden && dictation.stop();
    window.addEventListener("keydown", down, true);
    window.addEventListener("keyup", up, true);
    window.addEventListener("blur", gone);
    document.addEventListener("visibilitychange", hides);
    return () => {
      window.removeEventListener("keydown", down, true);
      window.removeEventListener("keyup", up, true);
      window.removeEventListener("blur", gone);
      document.removeEventListener("visibilitychange", hides);
    };
  }, [dictation, press]);
  if (isThere === false) return null;
  const share = far && far.total ? far.bytes / far.total : null;
  const name =
    isListening ? "Stop dictating" : phase === "settles" ? "Finishing the last words"
    : share !== null ? `Downloading the speech model, ${Math.floor(share * 100)}%` : "Dictate";
  return (
    <>
      {isListening && <Meter level={dictation.level} since={dictation.since} isLoading={isLoading && !isEmpty} />}
      <button
        ref={button} type="button" className={`ib rd mic ${isListening ? "rec" : ""} ${phase === "settles" ? "ending" : ""}`}
        aria-label={name} aria-pressed={isListening} title={share !== null || phase === "settles" ? name : withHint(isListening ? name : holds ? "Hold to dictate" : name, "dictate")}
        // Its place is kept until Servo has said whether there is one.
        style={isThere === null ? { visibility: "hidden" } : undefined}
        // The caret stays where the words will go.
        onMouseDown={(event) => event.preventDefault()}
        onPointerDown={(event) => {
          // A press that opened the dialog had no click.
          isDown.current = false;
          if (event.button !== 0 || !holds || dictation.isOn) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          isDown.current = true;
          press(true);
        }}
        onPointerUp={() => dictation.release()}
        onPointerCancel={() => dictation.release()}
        onClick={() => {
          // This click is the end of a press that was held.
          if (isDown.current) isDown.current = false;
          else press();
        }}
      >
        {share !== null && <span className="ring" aria-hidden style={{ "--p": share } as React.CSSProperties} />}
        <Ui of="mic" size={17} />
      </button>
    </>
  );
}

function Meter({ level, since, isLoading }: { level: Level; since: number; isLoading: boolean }) {
  const bars = useRef<HTMLSpanElement>(null);
  const [now, setNow] = useState(since);
  useEffect(() => level.subscribe(() => bars.current!.style.setProperty("--lv", String(level.now / 100))), [level]);
  useEffect(() => {
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(timer);
  }, [since]);
  return (
    <span className="hearing">
      {isLoading && <span className="mload" title="Keep talking, the first words take a few seconds">Loading the model</span>}
      <span ref={bars} className="wave" aria-hidden>{BARS.map((it, n) => <i key={n} style={{ "--b": it } as React.CSSProperties} />)}</span>
      <span className="num">{timeOf(now - since)}</span>
    </span>
  );
}
const timeOf = (ms: number) => {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
};

const megabytes = (bytes: number) => Math.ceil(bytes / 1e6);

/** What the owner reads before the first recording: what is downloaded, and who can use the microphone. */
export function DictationDialog({ dictation, host }: { dictation: Dictation; host: Host }) {
  const { asks, far } = useStore(dictation);
  if (!asks) return null;
  const close = () => dictation.close();
  const all = asks.is === "files" ? megabytes(asks.files.reduce((sum, it) => sum + it.bytes, 0)) : 0;
  return (
    <Dialog title="Dictation" width={500} className="dict" close={close}>
      <p>What you say becomes text in the message field. Speech is recognized on {HERE}, and audio is never stored or sent.</p>
      {asks.is === "files" && (
        <div className="card2">{asks.files.map((it) => <FileLine key={it.url} file={it} host={host} />)}</div>
      )}
      {asks.is === "loads" && (
        <div className="dload">
          <div className="track" role="progressbar" aria-label="Download" aria-valuemin={0} aria-valuemax={100} aria-valuenow={far?.total ? Math.floor((far.bytes / far.total) * 100) : 0}>
            <i style={{ transform: `scaleX(${far?.total ? far.bytes / far.total : 0})` }} />
          </div>
          <p className="num">{far?.total ? `${Math.floor(far.bytes / 1e6)} of ${megabytes(far.total)} MB` : "Starting the download"}</p>
        </div>
      )}
      {isMac && <p className="dnote">
        <Ui of="shield-check" size={15} />
        <span>macOS gives the microphone to Servo, and so to all that runs in it. Commands in the sandbox can’t record. A command outside of it, a hook, or an MCP server may be able to.</span>
      </p>}
      {asks.is === "files" && asks.problem && <Told isError text={asks.problem.message} hint={asks.problem.hint} />}
      <footer className="acts1">
        {asks.is === "files" ? (
          <>
            <button type="button" className="ch lt" onClick={close}>Not now</button>
            <button type="button" className="ch go" data-first onClick={() => dictation.install()}>{asks.problem ? "Try again" : `Download ${all} MB`}</button>
          </>
        ) : asks.is === "loads" ? (
          <>
            <button type="button" className="ch lt" onClick={() => dictation.stopInstall()}>Stop</button>
            <button type="button" className="ch" data-first onClick={close}>Go on working</button>
          </>
        ) : (
          <>
            <button type="button" className="ch lt" onClick={close}>Not now</button>
            <button type="button" className="ch go" data-first onClick={() => dictation.start()}>Start dictating</button>
          </>
        )}
      </footer>
    </Dialog>
  );
}

const FileLine = ({ file, host }: { file: Servo.VoiceFile; host: Host }) => (
  <Fact
    name={file.name} value={Words.sized(file.bytes)}
    help={<>{file.license}{" · "}<button type="button" className="lnk" title={file.page} onClick={() => host.openLink(file.page)}>{new URL(file.page).host}</button></>}
  />
);
