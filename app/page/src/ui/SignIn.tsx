import { useState } from "react";
import { type Looks, rootOf } from "../model/look";
import { useStore } from "../model/store";
import { useLight } from "./light";

/** What a browser shows that Servo doesn't know. `enter` answers why the code did not let it in. */
export function SignIn({ looks, first, enter }: { looks: Looks; first: string | null; enter: (code: string) => Promise<string | null> }) {
  const root = rootOf(useStore(looks).now, useLight());
  const [code, setCode] = useState("");
  const [said, setSaid] = useState(first);
  const [isBusy, setBusy] = useState(false);
  const isWhole = code.replace(/[^0-9a-z]/gi, "").length === 12;
  return (
    <Front {...{ root }}>
      <h1 className="big1">Sign in to Servo</h1>
      <p className="lead">Run <code>servo web</code> on the computer that Servo is on, and type the code it shows.</p>
      <form
        style={{ marginTop: 22 }}
        onSubmit={(event) => {
          event.preventDefault();
          if (!isWhole || isBusy) return;
          setBusy(true);
          void enter(code.trim()).then((it) => {
            setBusy(false);
            setSaid(it);
          });
        }}
      >
        <input
          type="text" className="well codef" autoFocus aria-label="Code" placeholder="7K3M-Q9TX-4HBC" maxLength={20} autoComplete="off" autoCapitalize="characters" spellCheck={false}
          value={code} onChange={(event) => setCode(event.target.value)}
        />
        <div className="acts1"><button type="submit" className="ch go" disabled={!isWhole || isBusy}>Sign in</button></div>
      </form>
      {said && <div className="says" role="alert"><span className="dot" style={{ background: "var(--bad)", marginTop: 6 }} /><Said text={said} /></div>}
    </Front>
  );
}

const WORDS = {
  new: ["Access password", "The link was right. This Servo also has a password."],
  set: ["Access password", "This Servo asks for a password now."],
  away: ["Welcome back", "You were away for a while. Type the access password to go on."],
} as const;

/** What a browser shows that Servo knows, before it is let in. `said` is why the last password didn't do. */
export function Password({ looks, why, said, give }: { looks: Looks; why: keyof typeof WORDS; said: string | null; give: (password: string) => void }) {
  const root = rootOf(useStore(looks).now, useLight());
  const [text, setText] = useState("");
  const [given, setGiven] = useState<typeof said | undefined>();
  // Each answer says something else, so what was given waits until then.
  const isBusy = given !== undefined && given === said;
  return (
    <Front {...{ root }}>
      <h1 className="big1">{WORDS[why][0]}</h1>
      <p className="lead">{WORDS[why][1]}</p>
      <form
        style={{ marginTop: 22 }}
        onSubmit={(event) => {
          event.preventDefault();
          if (!text || isBusy) return;
          setGiven(said);
          setText("");
          give(text);
        }}
      >
        <input
          type="password" className="well codef pass" autoFocus aria-label="Password" placeholder="Password" maxLength={1000} autoComplete="current-password"
          value={text} onChange={(event) => setText(event.target.value)}
        />
        <div className="acts1">
          <span className="p2" style={{ flex: 1 }}>Forgot it? <code>servo web password</code> sets another.</span>
          <button type="submit" className="ch go" disabled={!text || isBusy}>Continue</button>
        </div>
      </form>
      {said && !isBusy && <div className="says" role="alert"><span className="dot" style={{ background: "var(--bad)", marginTop: 6 }} /><Said text={said} /></div>}
    </Front>
  );
}

/** Something that keeps the page from starting. */
export function Stopped({ looks, title, text, act = "Try again", go = () => location.reload() }: { looks: Looks; title: string; text: string; act?: string; go?: () => void }) {
  const root = rootOf(useStore(looks).now, useLight());
  return (
    <Front {...{ root }}>
      <h1 className="big1">{title}</h1>
      <p className="lead"><Said text={text} /></p>
      <div className="acts1"><button type="button" className="ch go" onClick={go}>{act}</button></div>
    </Front>
  );
}

const Front = ({ root, children }: { root: ReturnType<typeof rootOf>; children: React.ReactNode }) => (
  <div className={root.className} style={root.style as React.CSSProperties}>
    <div className="win" style={{ position: "absolute", inset: 0 }}><div className="base" aria-hidden style={{ position: "absolute", inset: 0 }} /></div>
    <main className="front">{children}</main>
  </div>
);

/** `text`, where what is between backticks is code. */
const Said = ({ text }: { text: string }) => <span>{text.split("`").map((it, at) => (at % 2 ? <code key={at}>{it}</code> : it))}</span>;
