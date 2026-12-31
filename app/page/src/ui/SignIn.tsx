import { useState } from "react";
import { type Looks, rootOf } from "../model/look";
import { useStore } from "../model/store";
import { Ui } from "./icons";
import { useLight } from "./light";

/** What a browser shows that Servo doesn't know. `enter` answers why the code did not let it in. */
export function SignIn({ looks, first, enter }: { looks: Looks; first: string | null; enter: (code: string) => Promise<string | null> }) {
  const root = rootOf(useStore(looks).now, useLight());
  const [code, setCode] = useState("");
  const [said, setSaid] = useState(first);
  const [isBusy, setBusy] = useState(false);
  const isWhole = isCode(code);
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
        <CodeField code={code} setCode={setCode} />
        <div className="acts1"><button type="submit" className="ch go" disabled={!isWhole || isBusy}>Sign in</button></div>
      </form>
      <Wrong said={said} />
    </Front>
  );
}

const WORDS = {
  new: ["Access password", "The link was right. This Servo also has a password."],
  set: ["Access password", "This Servo asks for a password now."],
  away: ["Welcome back", "You were away for a while. Type the access password to go on."],
} as const;

/** What a browser shows that Servo knows, before it is let in. `said` is why the last password didn't do. */
export function Password({ looks, why, said, give, other }: {
  looks: Looks; why: keyof typeof WORDS; said: string | null; give: (password: string) => void;
  /** Goes to the passkey, which it stands in for. */
  other?: () => void;
}) {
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
          {other && <button type="button" className="ch" onClick={other}>Use passkey</button>}
          <button type="submit" className="ch go" disabled={!text || isBusy}>Continue</button>
        </div>
      </form>
      <Wrong said={isBusy ? null : said} />
    </Front>
  );
}

/** What a browser with a passkey shows after a while away. `use` answers why it didn't do, and `other` goes to what can stand in for it. */
export function UsePasskey({ looks, first, use, other }: { looks: Looks; first: string | null; use: () => Promise<string | null>; other: { name: string; go: () => void } }) {
  return (
    <Step
      looks={looks} title="Welcome back" text="You were away for a while. Use your passkey to go on." first={first}
      act={{ name: "Use passkey", does: use }} other={other}
    />
  );
}

/** Asked once of a browser that has none. */
export function OfferPasskey({ looks, add, not }: { looks: Looks; add: () => Promise<string | null>; not: () => void }) {
  return (
    <Step
      looks={looks} title="Add a passkey" first={null} act={{ name: "Add a passkey", does: add }} other={{ name: "Not now", go: not }}
      text="When you come back after 12 hours away, this browser then asks for your fingerprint, your face or a security key before it shows anything."
    />
  );
}

/** One thing to do, and another way on. The browser shows a dialog of its own meanwhile. */
function Step({ looks, title, text, first, act, other }: {
  looks: Looks; title: string; text: string; first: string | null; act: { name: string; does: () => Promise<string | null> }; other: { name: string; go: () => void };
}) {
  const root = rootOf(useStore(looks).now, useLight());
  const [said, setSaid] = useState(first);
  const [isBusy, setBusy] = useState(false);
  const does = () => {
    setBusy(true);
    setSaid(null);
    void act.does().then((it) => {
      setBusy(false);
      setSaid(it);
    });
  };
  return (
    <Front {...{ root }}>
      <h1 className="big1">{title}</h1>
      <p className="lead">{text}</p>
      <div className="acts1" style={{ marginTop: 20 }}>
        <button type="button" className="ch" disabled={isBusy} onClick={other.go}>{other.name}</button>
        <button type="button" className="ch go" autoFocus aria-disabled={isBusy} onClick={() => isBusy || does()}>{act.name}</button>
      </div>
      <Wrong said={said} />
    </Front>
  );
}

/** For a passkey that is gone: a code from the terminal opens the page, and takes the passkey away. */
export function WithoutPasskey({ looks, code: first, said, give, back }: { looks: Looks; code: string; said: string | null; give: (code: string) => void; back: () => void }) {
  const root = rootOf(useStore(looks).now, useLight());
  const [code, setCode] = useState(first);
  const [isBusy, setBusy] = useState(false);
  const isWhole = isCode(code);
  return (
    <Front {...{ root }}>
      <h1 className="big1">Go on without the passkey</h1>
      <p className="lead">Run <code>servo web</code> on the computer that Servo is on, and type the code it shows. This browser then forgets the passkey.</p>
      <form
        style={{ marginTop: 22 }}
        onSubmit={(event) => {
          event.preventDefault();
          if (!isWhole || isBusy) return;
          setBusy(true);
          give(code.trim());
        }}
      >
        <CodeField code={code} setCode={setCode} />
        <div className="acts1">
          <button type="button" className="ch" onClick={back}>Back</button>
          <button type="submit" className="ch go" disabled={!isWhole || isBusy}>Continue</button>
        </div>
      </form>
      <Wrong said={isBusy ? null : said} />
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

const isCode = (it: string) => it.replace(/[^0-9a-z]/gi, "").length === 12;
const CodeField = ({ code, setCode }: { code: string; setCode: (it: string) => void }) => (
  <input
    type="text" className="well codef" autoFocus aria-label="Code" placeholder="7K3M-Q9TX-4HBC" maxLength={20} autoComplete="off" autoCapitalize="characters" spellCheck={false}
    value={code} onChange={(event) => setCode(event.target.value)}
  />
);

const Wrong = ({ said }: { said: string | null }) =>
  said && <div className="says" role="alert"><Ui of="triangle-alert" size={16} color="var(--bad)" /><Said text={said} /></div>;

/** `text`, where what is between backticks is code. */
const Said = ({ text }: { text: string }) => <span>{text.split("`").map((it, at) => (at % 2 ? <code key={at}>{it}</code> : it))}</span>;
