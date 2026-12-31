import { Fragment, useEffect, useRef } from "react";
import type { Conversation } from "../model/conversation";
import { short, spelled } from "../model/seen";
import { SILENT, type Server } from "../model/server";
import { type Start, broughtBy } from "../model/start";
import { useStore } from "../model/store";
import { capital } from "../model/words";
import { Checkers } from "./Checkers";
import { Awaited } from "./Coming";
import { GitHubStep } from "./GitHub";
import { Icon, Ui } from "./icons";
import { Told } from "./Rows";
import { KeyAndModel, ProviderForm, Providers, Wrong, leadOf } from "./ProviderForm";
import { Lights } from "./Sidebar";

/** The first start, in place of the whole window. */
export function StartPage({ start, server, isShellSilent, newProject }: { start: Start; server: Server; isShellSilent: boolean; newProject: () => void }) {
  useStore(start);
  useStore(start.setup);
  useStore(start.github);
  useStore(server);
  const page = useRef<HTMLElement>(null);
  const { step, steps, setup, stands } = start;
  // The next page is read from its top, also by a screen reader.
  useEffect(() => {
    page.current?.scrollTo(0, 0);
    const title = page.current?.querySelector("h1");
    if (title && !page.current!.contains(document.activeElement)) title.focus();
  }, [step]);
  const at = steps.indexOf(stands);
  return (
    <main ref={page} className="setup">
      <nav className="steps" aria-label="Setting up" data-tauri-drag-region>
        <Lights margin={14} />
        {steps.map((name, n) => (
          <Fragment key={name}>
            <button
              type="button" className="crumb" disabled={!start.canGoTo(name)} aria-current={n === at ? "step" : undefined} onClick={() => start.goTo(name)}
              style={n > at ? { opacity: 0.7 } : undefined}
            >
              {name}
            </button>
            {n < steps.length - 1 && <span style={{ color: "var(--dim)" }}><Icon of="CHEV" /></span>}
          </Fragment>
        ))}
        {start.from && <><span style={{ flex: 1 }} data-tauri-drag-region /><button type="button" className="ch sml" onClick={() => start.close()}>Cancel</button></>}
      </nav>
      <div style={{ width: 560, maxWidth: "calc(100% - 48px)", margin: "auto", padding: "4px 0 30px", boxSizing: "border-box" }}>
        {step === "Folder" ? <Folder start={start} newProject={newProject} />
        : step === "Trust" ? <Trust start={start} />
        : step === "Provider" ? (
          <>
            <Title text="Who runs your models?" />
            {setup.choices && <p className="lead">{leadOf(setup.choices.providers)}</p>}
            <div style={{ marginTop: 24 }}><Providers setup={setup} picked={() => start.hasPicked()} /></div>
          </>
        ) : step === "Model" ? (
          <>
            <Title text={spelled(setup.at?.title ?? "")} />
            <KeyAndModel setup={setup} hasModels act="Continue" isBusy={start.isBusy} done={() => void start.toCheckers()} back={() => start.goTo("Provider")} />
          </>
        ) : step === "GitHub" ? <GitHubStep start={start} />
        : (
          <>
            <Title text="Who checks commands?" />
            <p className="lead" style={{ textWrap: "pretty" }}>
              Before a command that could change something runs, a second model checks it. It holds back risky ones that you didn’t ask for.
            </p>
            <Checkers setup={setup} isBusy={start.isBusy} done={() => void start.add()} />
          </>
        )}
        {start.problem && <Wrong problem={start.problem} />}
        {isShellSilent && !start.isWaking && <div className="says" role="status"><Told text={SILENT.message} hint={SILENT.hint} /></div>}
      </div>
      <Foot start={start} />
    </main>
  );
}

const Title = ({ text }: { text: string }) => <h1 className="big1" tabIndex={-1} style={{ outline: "none" }}>{text}</h1>;

const Folder = ({ start, newProject }: { start: Start; newProject: () => void }) => (
  <>
    <Title text="Where is your code?" />
    <p className="lead">Choose a folder, and Servo works in it. You can add others at any time.</p>
    <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 26 }}>
      <button type="button" className="pick1" disabled={start.isBusy} onClick={() => void start.choose()}>
        <Ui of="folder-open" size={18} stroke={1.4} />
        <span className="p1" style={{ flex: 1 }}>{start.isBusy ? <Awaited>Looking into the folder</Awaited> : "Choose a folder…"}</span>
        <Icon of="CHEV" />
      </button>
      <button type="button" className="pick1" disabled={start.isBusy} onClick={newProject}>
        <Ui of="folder-plus" size={18} stroke={1.4} />
        <span className="p1" style={{ flex: 1 }}>New project…</span>
        <Icon of="CHEV" />
      </button>
      <button type="button" className="pick1" disabled={start.isBusy} onClick={() => void start.chat()}>
        <Ui of="message-circle" size={18} stroke={1.4} />
        <span className="p1" style={{ flex: 1 }}>Just chat<span style={{ fontWeight: 400, color: "var(--dim)" }}> without a folder</span></span>
        <Icon of="CHEV" />
      </button>
    </div>
  </>
);

function Trust({ start }: { start: Start }) {
  const need = start.need!;
  const lines = broughtBy(need);
  return (
    <>
      <Title text="Do you trust this folder?" />
      <p className="lead">It can tell Servo what to load and start. Say yes only when you know who wrote it.</p>
      <p className="p2 cut" title={spelled(need.root)} style={{ margin: "20px 2px 7px" }}>{spelled(short(need.root))}</p>
      {lines.length > 0 && (
        <div className="card2">
          {lines.map((it) => (
            <div key={it.name} className="srow" title={it.all}>
              <Ui of={it.icon} size={17} stroke={1.4} color="var(--dim)" />
              <span style={{ flex: 1, minWidth: 0 }}>
                <span style={{ display: "block", fontSize: 14, lineHeight: "20px" }}>{it.name}</span>
                <span className="p2" style={{ overflowWrap: "anywhere" }}>{it.what}</span>
              </span>
            </div>
          ))}
        </div>
      )}
      {need.why && <p className="says">{spelled(need.why)}</p>}
      <div style={{ display: "flex", gap: 8, marginTop: 22 }}>
        <button type="button" className="ch" disabled={start.isBusy} onClick={() => start.goTo("Folder")}>Choose another folder</button>
        <span style={{ flex: 1 }} />
        {/* Trust is never the answer that a stray Return gives. */}
        <button type="button" className="ch" disabled={start.isBusy} onClick={() => void start.trust()}>Trust this folder</button>
      </div>
    </>
  );
}

function Foot({ start }: { start: Start }) {
  const isShort = start.needsProvider === false;
  const next = {
    Folder: isShort ? "" : "Next: a provider for your models", Trust: isShort ? (start.steps.includes("GitHub") ? "Next: GitHub, if you use it" : "Next: your first session") : "Next: a provider for your models",
    Provider: "Next: choose a model", Model: "Next: who checks commands", Permissions: start.steps.includes("GitHub") ? "Next: GitHub, if you use it" : "Last step",
    GitHub: start.github.isSignedIn ? "Last step" : "Last step, and you can leave it out",
  }[start.stands];
  return (
    <div className="next1" role="status">
      {start.isWaking ? <Awaited>Reading your shell’s settings, so Servo finds your tools</Awaited> : <span>{next}</span>}
    </div>
  );
}

/** Another key for the provider that refused the last one. */
export function FixKey({ at, server }: { at: Conversation; server: Server }) {
  const own = useRef<HTMLDialogElement>(null);
  useEffect(() => own.current?.showModal(), []);
  return (
    <dialog ref={own} className="quit fix" aria-label="Fix the key" onClose={() => at.fixes && at.hasFixed(false)}>
      <h2 style={{ marginBottom: 14 }}>Another key for {spelled(capital(at.fixes!))}</h2>
      <ProviderForm server={server} provider={at.fixes!} done={(name) => at.hasFixed(name !== null)} />
    </dialog>
  );
}
