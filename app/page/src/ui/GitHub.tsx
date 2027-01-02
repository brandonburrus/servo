import { useEffect } from "react";
import { spelled } from "../model/seen";
import type { Settings } from "../model/settings";
import { useStore } from "../model/store";
import type { Start } from "../model/start";
import { Awaited, ComingRows } from "./Coming";
import { Icon, Logo, SpaceIcon, Ui } from "./icons";
import { Wrong } from "./ProviderForm";
import { HERE } from "../model/system";

const WHAT_FOR = "Each session then shows the pull request of its branch, and you can read them all beside it";
/** What Servo does with the sign-in. Only auto-merge ever writes with it. */
const MAY = "Servo reads pull requests and issues with it. Only Auto-Merge changes anything, where you turn it on";
/** Anybody can ask for a code and talk somebody into entering it. */
const ONLY = "Enter only a code that Servo shows you.";

/** The page for GitHub in the settings: who is signed in, and what Servo can see of the workspaces. */
export function GitHubPage({ settings }: { settings: Settings }) {
  const it = useStore(settings.github);
  const { standing, code, problem } = it;
  const roots = settings.spaces.map((one) => one.root).join("\n");
  useEffect(() => {
    if (settings.server.state.is === "ready") void it.read(settings.spaces.map((one) => one.root));
  }, [it, roots, settings.server.state.is]);
  if (!standing) return problem ? <Wrong problem={problem} /> : <ComingRows label="Reading the sign-in" as="srow" icon={24} end={84} className="card2" rows={[[110, 220]]} />;
  const { via, login } = standing;
  const who = login ? spelled(login) : "Signed in";
  return (
    <>
      <section aria-label="Account">
        <div className="card2">
          <div className="srow">
            <span className="tile"><Logo provider="GitHub" size={19} /></span>
            <span style={{ flex: 1, minWidth: 0 }}>
              <span className={`lb ${code ? "ghc" : ""}`}>{code ? code.code : via === "none" ? "Not signed in" : who}</span>
              <span className="hp">
                {code ? <>Enter this code on GitHub. {ONLY}</>
                : via === "none" ? WHAT_FOR
                : via === "gh" ? `Through gh, the command line tool of GitHub, which is signed in on ${HERE}`
                : MAY}
              </span>
            </span>
            {code ? (
              <>
                <button type="button" className="tx" onClick={it.cancel}>Cancel</button>
                {it.isWaiting && <span role="status" style={{ color: "var(--dim)" }}><Awaited>Waiting for GitHub</Awaited></span>}
                <button type="button" className="ch lt" onClick={it.open}>Copy and open GitHub</button>
              </>
            ) : via === "servo" ? <button type="button" className="ch lt" disabled={it.isBusy} onClick={() => void it.signOut()}>Sign out</button>
            : <button type="button" className="ch lt" disabled={it.isBusy} onClick={() => void it.signIn()}>Sign in…</button>}
          </div>
        </div>
      </section>
      {problem && <Wrong problem={problem} />}
      {via !== "none" && (
        <section aria-label="Repositories of your projects">
          <h3>Repositories of your projects</h3>
          <div className="card2">
            {it.repositories.map((one) => {
              const space = settings.spaces.find((space) => space.root === one.root);
              return (
                <div key={one.root} className="srow" role="group" aria-label={one.name}>
                  <SpaceIcon icon={space?.icon ?? null} color={space?.color ?? null} size={17} />
                  <span style={{ flex: 1, minWidth: 0 }}>
                    <span className="lb">{spelled(one.name)}</span>
                    <span className="hp">
                      {space?.name}{one.state === "hidden" ? (via === "gh" ? ". The login of gh can’t see it" : ". Private, and Servo can’t see it yet") : one.state === "unread" ? ". GitHub did not answer" : ""}
                    </span>
                  </span>
                  {one.state === "shown" ? <span style={{ color: "var(--dim)" }}>Shown</span>
                  : one.state === "hidden" && via === "servo" && <button type="button" className="ch lt" aria-label={`Choose ${one.name}`} onClick={it.choose}>Choose…</button>}
                </div>
              );
            })}
            {via === "servo" ? (
              <div className="srow">
                <span className="tile"><Logo provider="GitHub" size={19} /></span>
                <span style={{ flex: 1, minWidth: 0 }}>
                  <span className="lb">Other repositories</span>
                  <span className="hp">Chosen on GitHub. An owner of an organization may have to agree</span>
                </span>
                <button type="button" className="ch lt" onClick={it.choose}>Choose…</button>
              </div>
            ) : !it.repositories.length && <div className="srow"><span className="hp">None of them has its repository on GitHub</span></div>}
          </div>
        </section>
      )}
    </>
  );
}

/** The last step of the first start, which can be left out. */
export function GitHubStep({ start }: { start: Start }) {
  const it = useStore(start.github);
  const { code, problem, standing } = it;
  const logo = <div style={{ display: "flex", justifyContent: "center", marginBottom: 22 }}><Logo provider="GitHub" size={52} /></div>;
  const title = (text: string) => <h1 className="big1" tabIndex={-1} style={{ outline: "none", textAlign: "center" }}>{text}</h1>;
  const lead = (text: string) => <p className="lead" style={{ textAlign: "center" }}>{text}</p>;
  const finish = () => void start.finish();
  if (code)
    return (
      <>
        {logo}{title("Enter this code on GitHub")}{lead(`Your browser opens the page that asks for it. ${ONLY}`)}
        <div className="card2 ghb">{code.code}</div>
        <div style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 20 }}>
          <button type="button" className="ch" onClick={it.cancel}>Cancel</button>
          <span role="status" style={{ flex: 1, display: "flex", justifyContent: "flex-end", alignItems: "center", gap: 8, color: "var(--dim)", paddingRight: 8 }}>
            {it.isWaiting && <Awaited>Waiting for GitHub</Awaited>}
          </span>
          <button type="button" className="ch go lg" onClick={it.open}>Copy and open GitHub</button>
        </div>
      </>
    );
  if (it.isSignedIn) {
    const [one] = it.repositories;
    return (
      <>
        {logo}{title(`Signed in${standing?.login ? ` as ${spelled(standing.login)}` : ""}`)}
        {lead("Public repositories work now. For a private one, choose on GitHub that Servo may see it.")}
        {one && (
          <div className="card2" style={{ marginTop: 24 }}>
            <div className="srow">
              <Ui of="folder" size={17} stroke={1.4} color="var(--dim)" />
              <span style={{ flex: 1, minWidth: 0 }}>
                <span style={{ display: "block", fontSize: 14, lineHeight: "20px" }}>{spelled(one.name)}</span>
                <span className="p2">{one.state === "shown" ? "Its pull requests show now" : one.state === "hidden" ? "Private, and Servo can’t see it yet" : "GitHub did not answer"}</span>
              </span>
              {one.state === "shown" ? <Icon of="CHECK" /> : <button type="button" className="ch sml" onClick={it.choose}>Choose repositories…</button>}
            </div>
          </div>
        )}
        <div style={{ display: "flex", alignItems: "center", marginTop: 20 }}>
          <span style={{ flex: 1, color: "var(--dim)" }}>{one?.state === "hidden" ? `An owner of ${spelled(one.name.split("/")[0]!)} may have to agree` : ""}</span>
          <button type="button" className="ch go lg" onClick={finish}>Start</button>
        </div>
      </>
    );
  }
  return (
    <>
      {logo}{title("Do you use GitHub?")}
      {lead("Sign in, and each session shows the pull request of its branch. Servo reads them, and changes nothing there unless you turn on Auto-Merge.")}
      <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 26 }}>
        <button type="button" className="pick1" disabled={it.isBusy} onClick={() => void it.signIn()}>
          <Ui of="external-link" size={18} stroke={1.4} />
          <span className="p1" style={{ flex: 1 }}>Sign in to GitHub…</span>
          <Icon of="CHEV" />
        </button>
        <button type="button" className="pick1" onClick={finish}>
          <Ui of="arrow-right" size={18} stroke={1.4} />
          <span style={{ flex: 1 }}><span className="p1">Not now</span><span className="p2">It stays in the settings</span></span>
          <Icon of="CHEV" />
        </button>
      </div>
      {problem && <Wrong problem={problem} />}
    </>
  );
}
