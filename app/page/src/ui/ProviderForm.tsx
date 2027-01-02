import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useState } from "react";
import { spelled } from "../model/seen";
import { Problem, type Server } from "../model/server";
import { APIS, type Chosen, Key, Setup, fits, freeName, hostOf, isReady, offered } from "../model/setup";
import { useStore } from "../model/store";
import { Awaited, ComingRows } from "./Coming";
import { price, room } from "./ModelCard";
import { Told } from "./Told";
import { Icon, Logo, NoLogo } from "./icons";
import { Grow } from "./Parts";
import { HERE } from "../model/system";

/** What is wrong, under the field or list that it is about. */
export const Wrong = ({ problem }: { problem: Problem }) => (
  <div className="says" role="alert"><Told isError text={problem.message} hint={problem.hint} /></div>
);

const Text = ({ label, value, change, hint, ...rest }: {
  label: string; value: string; change: (text: string) => void; hint?: string; isSecret?: boolean; pasted?: (text: string) => void; focus?: boolean;
}) => (
  <input
    type={rest.isSecret ? "password" : "text"} className="well in1" aria-label={label} placeholder={hint ?? label} value={value}
    autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false} autoFocus={rest.focus ?? false}
    onChange={(event) => {
      const isPaste = (event.nativeEvent as InputEvent).inputType === "insertFromPaste";
      (isPaste && rest.pasted ? rest.pasted : change)(event.target.value);
    }}
  />
);

export const Radio = ({ isOn, pick, className, children }: { isOn: boolean; pick: () => void; className: string; children: ReactNode }) => (
  <button type="button" role="radio" aria-checked={isOn} className={`${className} ${isOn ? "on" : ""}`} onClick={pick}>
    <span className={`rad1 ${isOn ? "on" : ""}`} />{children}
  </button>
);

/** What is there to say of a provider before it is chosen. */
function noteOf(it: Servo.ProviderChoice): string {
  if (it.untested) return "From models.dev, not tried with Servo";
  if (it.running) return `Runs on ${HERE}`;
  if (it.local) return "Not running";
  if (it.signs_in) return "Uses its own sign-in";
  return it.key_env_set?.length ? "Key found in your shell" : "";
}

const COUNTS = ["None", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight"];
export function leadOf(choices: Servo.ProviderChoice[]): string {
  const ready = offered(choices, "").filter(isReady).length;
  if (!ready) return "Most need a key, which goes to your keychain.";
  return `${COUNTS[ready]} ${ready === 1 ? "is" : "are"} ready to use. The others need a key.`;
}

/** The providers there are, with a search for the rest. */
export function Providers({ setup, picked = () => {} }: { setup: Setup; picked?: () => void }) {
  useStore(setup);
  const [search, setSearch] = useState("");
  const [isOther, setOther] = useState(false);
  const { choices, problem } = setup;
  if (problem && !choices)
    return (
      <>
        <Wrong problem={problem} />
        <div className="foot1"><span /><button type="button" className="ch" onClick={() => void setup.load()}>Try again</button></div>
      </>
    );
  if (!choices) return (
    <ComingRows label={`Looking at what is set up, and for servers on ${HERE}`} as="pick1" icon={20} style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }} rows={[84, 62, 96, 70, 58, 88, 74, 66]} />
  );
  if (isOther) return <Other taken={setup.taken} back={() => setOther(false)} go={(url, api, name) => {
    setup.other(url, api, name);
    picked();
  }} />;
  const pick = (it: Chosen) => {
    setup.choose(it);
    picked();
  };
  const shown = offered(choices.providers, search);
  return (
    <>
      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
        {shown.map((it) => {
          const note = noteOf(it);
          return (
            <button key={it.name} type="button" className="pick1" onClick={() => pick(it)}>
              <span style={{ width: 20, display: "flex", flex: "none", justifyContent: "center" }}>
                {it.untested ? <NoLogo size={20} /> : <Logo provider={it.title} size={20} />}
              </span>
              <span style={{ flex: 1, minWidth: 0 }}>
                <span className="p1 cut">{spelled(it.title)}</span>
                {note && <span className={`p2 cut ${isReady(it) ? "found" : ""}`}>{note}</span>}
              </span>
            </button>
          );
        })}
      </div>
      {!shown.length && <p className="says" role="status">No provider is called that. Try its address.</p>}
      <div style={{ marginTop: 10, display: "flex", gap: 8 }}>
        <input
          type="search" className="well in1" aria-label="Find a provider" placeholder="Find another provider" value={search} spellCheck={false}
          onChange={(event) => setSearch(event.target.value)} style={{ flex: 1, minWidth: 0, height: 36, borderRadius: 18 }}
        />
        <button type="button" className="ch" style={{ height: 36, whiteSpace: "nowrap" }} onClick={() => setOther(true)}>Another address…</button>
      </div>
    </>
  );
}

/** A server that is not listed: where it is, what it speaks, and a name. */
function Other({ taken, back, go }: { taken: string[]; back: () => void; go: (url: string, api: string, name: string) => void }) {
  const [url, setUrl] = useState("");
  const [api, setApi] = useState<string>(APIS[0][0]);
  const [own, setOwn] = useState<string | null>(null);
  const [isTold, setTold] = useState(false);
  const isGood = hostOf(url.trim()) !== null;
  const name = own ?? (isGood ? freeName(url.trim(), taken) : "");
  const wrong =
    !isGood ? "Start the address with https://, or http:// for a server on your own network"
    : !fits(name) ? "Use only letters, digits, dots, dashes, and underscores in the name"
    : taken.includes(name) ? `There is already a provider called ${name}` : null;
  return (
    <form
      style={{ display: "flex", flexDirection: "column", gap: 8 }}
      onSubmit={(event) => {
        event.preventDefault();
        if (wrong) setTold(true);
        else go(url.trim(), api, name);
      }}
    >
      <h2 className="chkh">Address</h2>
      <Text label="Address" hint="https://api.example.com/v1" value={url} change={setUrl} focus />
      <h2 className="chkh" style={{ marginTop: 10 }}>What it speaks</h2>
      <div className="card2" role="radiogroup" aria-label="What it speaks">
        {APIS.map(([id, about]) => (
          <div key={id} className="srow" style={{ padding: 0 }}>
            <Radio className="srow" isOn={api === id} pick={() => setApi(id)}><span style={{ flex: 1, fontSize: 14 }}>{about}</span></Radio>
          </div>
        ))}
      </div>
      <h2 className="chkh" style={{ marginTop: 10 }}>Name</h2>
      <Text label="Name" hint="Its models are written as name/model" value={name} change={setOwn} />
      {isTold && wrong && <Wrong problem={new Problem(wrong)} />}
      <div className="foot1">
        <button type="button" className="ch" style={{ flex: "none" }} onClick={back}>Back</button>
        <span style={{ flex: 1 }} />
        <button type="submit" className="ch go lg">Continue</button>
      </div>
    </form>
  );
}

/** Where a provider of the public catalog is, for the owner to look at before it gets a key. */
function Address({ setup, back }: { setup: Setup; back: () => void }) {
  const [value, setValue] = useState("");
  const [isTold, setTold] = useState(false);
  const { at, missing } = setup;
  const title = spelled(at!.title);
  const isGood = missing === null || (missing === "" ? hostOf(value.trim()) !== null : fits(value.trim()));
  const wrong = missing === "" ? "Start it with https://" : "Use only letters, digits, dots, dashes, and underscores";
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (!isGood) return setTold(true);
        if (missing === null) return setup.agrees();
        setup.fill(value);
        setValue("");
        setTold(false);
      }}
    >
      {missing === "" ? <p className="lead">Where is {title}? The catalog does not say.</p>
      : missing ? <p className="lead">Its address needs your {spelled(missing)}.</p>
      : <p className="lead">Your key for {title} will be sent to this address. It comes from the public models.dev catalog, so check that it is the right one.</p>}
      <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 22 }}>
        {missing !== "" && <div className="paper" style={{ padding: "11px 14px", borderRadius: 12, fontFamily: "var(--code)", fontSize: 12.5, lineHeight: "20px", overflowWrap: "anywhere", userSelect: "text", WebkitUserSelect: "text" }}>{spelled(at!.base_url)}</div>}
        {missing !== null && <Text key={missing} label={missing || "Address"} hint={missing ? spelled(missing) : "https://api.example.com/v1"} value={value} change={setValue} focus />}
      </div>
      {isTold && !isGood && <Wrong problem={new Problem(wrong)} />}
      <div className="foot1">
        <button type="button" className="ch" style={{ flex: "none" }} onClick={back}>Choose another</button>
        <span style={{ flex: 1 }} />
        <button type="submit" className="ch go lg">{missing === null ? "It is right" : "Continue"}</button>
      </div>
    </form>
  );
}

/** Where a key comes from: a variable of the shell, or the clipboard. */
export function KeyFields({ store, title, usual, hint = "Paste your key", mayBeNone = false }: {
  store: Key; title: string; usual?: string[]; hint?: string; mayBeNone?: boolean;
}) {
  useStore(store);
  const { way, found, keepsKeys } = store;
  const typed = keepsKeys ? "paste" : "variable";
  const hasChoice = found.length > 0 || mayBeNone;
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      {hasChoice && (
        <div role="radiogroup" aria-label="Key" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {found.map((name) => (
            <Radio key={name} className="pick1" isOn={way === "shell" && store.from === name} pick={() => store.use("shell", name)}>
              <span style={{ flex: 1, minWidth: 0 }}><span className="p1">Use the key from your shell</span><span className="p2 cut">{spelled(name)}</span></span>
            </Radio>
          ))}
          <Radio className="pick1" isOn={way === typed} pick={() => store.use(typed)}>
            <span style={{ flex: 1 }}>
              <span className="p1">{keepsKeys ? "Paste a key" : "Use another variable"}</span>
              <span className="p2">{keepsKeys ? "Goes to your keychain, and is never shown again" : "There is no keychain that Servo could keep a key in"}</span>
            </span>
          </Radio>
          {mayBeNone && (
            <Radio className="pick1" isOn={way === "none"} pick={() => store.use("none")}>
              <span style={{ flex: 1 }}><span className="p1">It needs no key</span></span>
            </Radio>
          )}
        </div>
      )}
      {way === "paste" && (
        <Text
          key="paste" label={`Key for ${spelled(title)}`} hint={hint} isSecret value={store.pasted} focus
          change={(it) => store.paste(it)} pasted={(it) => store.paste(it, true)}
        />
      )}
      {way === "variable" && (
        <Text key="variable" label="Variable" hint={`The variable that holds it${usual?.[0] ? `, such as ${spelled(usual[0])}` : ""}`} value={store.variable} focus change={(it) => store.names(it)} />
      )}
    </div>
  );
}

function Checked({ setup, children }: { setup: Setup; children?: string }) {
  const key = useStore(setup.key!);
  const { check, value } = key;
  const title = spelled(setup.at!.title);
  const say = (icon: ReactNode, text: string) => <p className="says" role="status">{icon}{text}</p>;
  const says = (text: string) => <p className="says" role="status"><Awaited>{text}</Awaited></p>;
  switch (check.is) {
    case "none": return value || key.way !== "paste" ? null : say(null, "Servo checks the key as soon as it is there. That costs nothing");
    case "asking": return says(setup.needsKey && key.way !== "none" ? "Checking the key. That costs nothing" : `Asking ${title} for its models`);
    case "good": {
      const works = check.note ? spelled(check.note) : setup.needsKey && key.way !== "none" ? "The key works" : setup.at!.local ? `${title} answers on ${HERE}` : `${title} answers`;
      return say(<Icon of="CHECK" />, `${works.replace(/\.$/, "")}${children ? `. ${children}` : ""}`);
    }
    case "skipped": return say(<i className="dot" />, "The key was not checked");
    case "bad":
      return (
        <>
          <Wrong problem={check.problem} />
          <div className="foot1">
            <span />
            <button type="button" className="ch" onClick={() => key.skip()}>Continue without checking</button>
            <button type="button" className="ch" onClick={() => void key.try()}>Try again</button>
          </div>
        </>
      );
  }
}

/** What a model is like, in a few words. */
function modelNote(it: Servo.OfferedModel): string {
  const cost = it.price;
  const parts = [];
  if (it.context_window) parts.push(`${room(it.context_window)} context`);
  if (cost) parts.push(!cost.input_micros && !cost.output_micros ? "Free" : `${price(cost.input_micros)} in, ${price(cost.output_micros)} out`);
  return parts.join(" · ");
}

/** The models of the provider, the ones that most look for first. */
export function Models({ setup, chosen, pick, label = "Model" }: { setup: Setup; chosen: string; pick: (id: string) => void; label?: string }) {
  const [search, setSearch] = useState("");
  const { models } = setup;
  const can = models.filter((it) => !it.unusable);
  if (!can.length)
    return <Text label={label} hint="The ID of the model" value={chosen} change={pick} />;
  const words = search.trim().toLowerCase();
  const found = words ? can.filter((it) => `${it.display_name ?? ""} ${it.id}`.toLowerCase().includes(words)) : setup.first;
  // The one that was searched for stays in view.
  const own = !words && can.find((it) => it.id === chosen && !found.includes(it));
  const shown = (own ? [own, ...found] : found).slice(0, 60);
  return (
    <>
      <div className="card2 mlist scroll" role="radiogroup" aria-label={label}>
        {shown.map((it) => (
          <Radio key={it.id} className="srow" isOn={it.id === chosen} pick={() => pick(it.id)}>
            <span className="cut" title={spelled(it.id)} style={{ flex: 1, fontSize: 14, textAlign: "left" }}>{spelled(it.display_name ?? it.id)}</span>
            <span className="p2" style={{ whiteSpace: "nowrap" }}>{modelNote(it)}</span>
          </Radio>
        ))}
        {!shown.length && <div className="srow" style={{ color: "var(--dim)" }}>No model is called that</div>}
      </div>
      {can.length > setup.first.length && (
        <input
          type="search" className="well in1" aria-label="Find a model" placeholder={`Find one of ${can.length} models`} value={search} spellCheck={false}
          onChange={(event) => setSearch(event.target.value)} style={{ marginTop: 10, height: 36, borderRadius: 18 }}
        />
      )}
    </>
  );
}

/** The key of the chosen provider, and with `hasModels` the model that sessions start on. */
export function KeyAndModel({ setup, hasModels, act, isBusy, done, back }: {
  setup: Setup; hasModels: boolean; act: string; isBusy: boolean; done: () => void; back: () => void;
}) {
  useStore(setup);
  const { at, key } = setup;
  if (!at) return null;
  if (!setup.hasAddress) return <Address setup={setup} back={back} />;
  const goes = setup.isAnswered && (!hasModels || !!setup.model.trim());
  const hasNone = !setup.models.length;
  return (
    <>
      {setup.needsKey && (
        <>
          {!key!.found.length && !setup.mayBeKeyless && key!.keepsKeys && <p className="lead">Your key goes to the keychain, and is never shown again.</p>}
          <div style={{ marginTop: 22 }}>
            <KeyFields key={at.name} store={key!} title={at.title} usual={at.key_env ?? []} mayBeNone={setup.mayBeKeyless} />
          </div>
        </>
      )}
      {hasModels ? <Checked setup={setup}>{hasNone ? "It lists no models, so type the ID of one" : "Choose a model"}</Checked> : <Checked setup={setup} />}
      {hasModels && key?.check.is === "asking" && <div style={{ paddingTop: 16 }}><ComingRows label="Asking for the models" as="srow" end={110} className="card2" rows={[130, 104, 146, 92]} /></div>}
      <Grow show={setup.isAnswered}>
        {hasModels && <div style={{ paddingTop: 16 }}><Models setup={setup} chosen={setup.model} pick={(id) => setup.picks(id)} /></div>}
        {setup.problem && <Wrong problem={setup.problem} />}
        <div className="foot1">
          <span>{hasModels ? "You can change it for each session" : ""}</span>
          <button type="button" className="ch go lg" disabled={!goes || isBusy} onClick={done}>{act}</button>
        </div>
      </Grow>
    </>
  );
}

/**
 * Add a provider, or give the one called `provider` another key. It has no title of its own. `done` hears
 * the provider's name once it is saved, and `null` when the owner leaves it.
 */
export function ProviderForm({ server, provider, done }: { server: Server; provider?: string; done: (name: string | null) => void }) {
  return provider === undefined
    ? <AddProvider server={server} done={done} />
    : <ChangeKey key={provider} server={server} provider={provider} done={done} />;
}

function AddProvider({ server, done }: { server: Server; done: (name: string | null) => void }) {
  const [setup] = useState(() => new Setup(server));
  useStore(setup);
  useEffect(() => {
    void setup.load();
    return () => setup.leave();
  }, [setup]);
  const cancel = <div className="foot1"><span /><button type="button" className="ch" onClick={() => done(null)}>Cancel</button></div>;
  if (!setup.at) return <><Providers setup={setup} />{cancel}</>;
  return (
    <>
      <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
        <button type="button" className="ib" aria-label="Back to the providers" title="Back to the providers" onClick={() => setup.leave()}><Icon of="BACK" /></button>
        <span className="p1">{spelled(setup.at.title)}</span>
      </div>
      <KeyAndModel
        setup={setup} hasModels={setup.isFirst} act="Add" isBusy={setup.isAdding} back={() => setup.leave()}
        done={() => void setup.add().then((is) => is && done(setup.at!.name))}
      />
      {cancel}
    </>
  );
}

function ChangeKey({ server, provider, done }: { server: Server; provider: string; done: (name: string | null) => void }) {
  const [known, setKnown] = useState<{ store: Key; title: string; usual: string[] } | null>(null);
  const [problem, setProblem] = useState<Problem | null>(null);
  useEffect(() => {
    let isOver = false;
    const load = async () => {
      const [{ providers }, choices] = await Promise.all([server.again("providers.list", {}), server.again("providers.presets", {})]);
      if (isOver) return;
      const own = providers.find((it) => it.name === provider);
      if (!own) throw new Problem(`No provider is called ${spelled(provider)}`);
      const of = choices.providers.find((it) => it.preset && it.preset === own.preset);
      const store = new Key(of?.key_env_set ?? [], choices.keeps_keys, async (key) => (await server.ask("providers.set_key", { name: provider, key })).note, false);
      // The key that was refused is most likely the shell's, so another one is expected.
      if (choices.keeps_keys) store.way = "paste";
      setKnown({ store, title: own.title ?? own.name, usual: of?.key_env ?? [] });
    };
    load().catch((error: unknown) => isOver || setProblem(Problem.of(error)));
    return () => {
      isOver = true;
    };
  }, [server, provider]);
  const cancel = <button type="button" className="ch" onClick={() => done(null)}>Cancel</button>;
  if (problem) return <><Wrong problem={problem} /><div className="foot1"><span />{cancel}</div></>;
  if (!known) return <><ComingRows label="Looking at what is set up" as="srow" end={120} className="card2" rows={[96]} /><div className="foot1"><span />{cancel}</div></>;
  return <Changing {...known} cancel={cancel} done={() => done(provider)} />;
}

function Changing({ store, title, usual, cancel, done }: {
  store: Key; title: string; usual: string[]; cancel: ReactNode; done: () => void;
}) {
  useStore(store);
  const { check } = store;
  const isAsking = check.is === "asking";
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (!isAsking) void store.try().then((is) => is && done());
      }}
    >
      <KeyFields store={store} title={title} usual={usual} />
      {check.is === "bad" ? <Wrong problem={check.problem} />
      : <p className="says" role="status">{isAsking ? <Awaited>Checking the key. That costs nothing</Awaited> : "Servo checks the key before it keeps it. That costs nothing"}</p>}
      <div className="foot1">
        <span />{cancel}
        <button type="submit" className="ch go lg" disabled={!store.value || isAsking}>Save</button>
      </div>
    </form>
  );
}
