import { createRoot, type Root } from "react-dom/client";
import { hasOwn, offered, uses, wasOffered } from "./host/passkey";
import { type AsksPasskey, type Gives, Out, WRITES, settingsPage, type WebHost } from "./host/web";
import type { Desk } from "./model/desk";
import { Folders } from "./model/folders";
import type { Looks } from "./model/look";
import type { Place } from "./model/place";
import { Problem, type Server } from "./model/server";
import { Settings } from "./model/settings";
import type { Own } from "./model/sidebar";
import { FolderLayer } from "./ui/FolderSheet";
import { SettingsLayer } from "./ui/SettingsLayer";
import { OfferPasskey, Password, SignIn, Stopped, UsePasskey, WithoutPasskey } from "./ui/SignIn";

/** What a browser does beside the page that it shares with the Mac app. */

const WRONG = "This code doesn’t work. Run `servo web` for a new one.";
const OLD = "This link no longer works. Run `servo web` for a new one.";

/** Goes on once Servo has let this browser in. */
export async function enters(host: WebHost, looks: Looks, root: Root) {
  document.documentElement.classList.add("away");
  const stops = (title: string, text: string) => {
    root.render(<Stopped looks={looks} title={title} text={text} />);
    return new Promise<never>(() => {});
  };
  let left = 0;
  /** Why Servo refused what was given for the passkey, which ends the connection. */
  let wrong: "passkey" | "code" | null = null;
  const forPasskey = (it: AsksPasskey, done: (gives: Gives) => void) => {
    const { left: tries } = it;
    const passkey = (first: string | null = null) => root.render(
      <UsePasskey
        key={it.challenge} looks={looks} first={first} other={tries === undefined ? { name: "My passkey is gone", go: () => code(null) } : { name: "Use the password", go: password }}
        use={() => uses(it).then((used) => (done({ passkey: used }), null), () => UNUSED)}
      />,
    );
    const password = () => root.render(<Password key="stands in" looks={looks} why="away" said={null} give={(it) => done({ password: it })} other={() => passkey()} />);
    const code = (said: string | null) => root.render(
      <WithoutPasskey key={`code ${it.challenge}`} looks={looks} code={said ? "" : (host.code ?? "")} said={said} give={(it) => done({ code: it })} back={() => passkey()} />,
    );
    if (wrong === "code") code(WRONG);
    else passkey(wrong && UNUSED);
    wrong = null;
  };
  host.asks = (it, isNew) => new Promise((done) => {
    if ("passkey" in it) {
      left = it.left ?? 0;
      return forPasskey(it, done);
    }
    const more = it.left === 1 ? "One more try" : `${it.left} more tries`;
    const said = it.left < left ? `That isn’t the password. ${more}, then this browser is signed out.` : null;
    ({ left } = it);
    root.render(<Password looks={looks} why={isNew ? "new" : it.away ? "away" : "set"} said={said} give={(password) => done({ password })} />);
  });
  /** A browser that was wrong too often is a new one from then on. */
  const isOut = async () => {
    await host.forgets();
    root.render(
      <Stopped
        looks={looks} title="This browser was signed out" act="I have a code" go={() => location.reload()}
        text="The password was wrong five times. Run `servo web` on the computer that Servo is on for a new link."
      />,
    );
    return new Promise<never>(() => {});
  };
  if (!crypto.subtle || !("indexedDB" in window))
    return stops("This browser can’t sign in", "Servo needs a current version of Chrome, Edge, Firefox or Safari, and an address that begins with localhost.");
  try {
    const comes = async (): Promise<Awaited<ReturnType<WebHost["enter"]>>> => {
      try {
        return await host.enter();
      } catch (error) {
        if (!(error instanceof Out) || (error.why !== "passkey" && error.why !== "code")) throw error;
        wrong = error.why;
        return comes();
      }
    };
    const { isIn, hadLink } = await comes();
    if (isIn) {
      host.asks = null;
      return await offers(host, looks, root);
    }
    await new Promise<void>((done) => {
      const enter = async (code: string) => {
        try {
          await host.signIn(code);
          done();
          return null;
        } catch (error) {
          if (error instanceof Out && error.why === "password") return isOut();
          return error instanceof Out ? SAID[error.why] : String(error);
        }
      };
      root.render(<SignIn looks={looks} first={hadLink ? OLD : null} enter={enter} />);
    });
    host.asks = null;
    await offers(host, looks, root);
  } catch (error) {
    if (error instanceof Out && error.why === "password") return isOut();
    if (!(error instanceof Out)) return stops("This browser can’t sign in", "It keeps no data for this page. A private window or a setting can be the reason.");
    if (error.why === "full") return stops("Too many pages are open", "Close Servo in another tab, then try again.");
    return stops("Servo isn’t there", "Run `servo web` on the computer that Servo is on, then try again.");
  }
}

const UNUSED = "The passkey wasn’t used. Try again.";

/** Offer a passkey once to a browser that can make one by itself. */
async function offers(host: WebHost, looks: Looks, root: Root) {
  const { passkey } = host.browsers;
  if (!passkey || wasOffered() || !(await hasOwn())) return;
  await new Promise<void>((done) => {
    const add = async () => {
      try {
        await passkey.add();
        done();
        return null;
      } catch (error) {
        return `${Problem.of(error).message}. Try again, or go on without one.`;
      }
    };
    root.render(<OfferPasskey looks={looks} add={add} not={() => (offered(true), done())} />);
  });
}

const SAID: Record<Out["why"], string> = {
  password: WRONG, passkey: WRONG, code: WRONG, browser: WRONG, unreadable: WRONG,
  failed: "Servo couldn’t write down this browser. Look at what `servo web` says in the terminal.",
  full: "Too many pages are open. Close Servo in another tab, then try again.",
  away: "Servo isn’t there. Run `servo web`, then try again.",
};

/** The dialog for a folder, which is over whatever is shown. */
export function beside(host: WebHost, looks: Looks, server: Server) {
  host.folders = new Folders(server);
  const at = document.body.appendChild(document.createElement("div"));
  createRoot(at).render(<FolderLayer folders={host.folders} looks={looks} />);
}

/**
 * Show the settings over the page that is open, which goes on under them. They are in the address, so that
 * the browser's Back closes them and a reload keeps them.
 */
export function settles(host: WebHost, looks: Looks) {
  const root = createRoot(document.body.appendChild(document.createElement("div")));
  let now: Settings | null = null;
  const hide = () => {
    root.render(null);
    void now?.server.leave();
    now = null;
  };
  const close = () => {
    if (!now) return;
    hide();
    if ((history.state as { settings?: boolean } | null)?.settings) history.back();
    else history.replaceState(null, "", location.pathname);
  };
  const show = () => {
    const page = settingsPage();
    if (page === null) return hide();
    if (now) return;
    now = new Settings(host.forSettings());
    root.render(<SettingsLayer settings={now} looks={looks} first={page} close={close} />);
    void now.start();
  };
  host.settles = (page) => {
    history.pushState({ settings: true }, "", `${location.pathname}?settings=${encodeURIComponent(page)}`);
    show();
  };
  addEventListener("popstate", show);
  addEventListener(WRITES, close);
  show();
}

/** Several tabs keep the same workspaces and sessions, and any of them can be closed at any time. */
export function shares(host: WebHost, desk: Desk) {
  const OWN = "servo.workspaces";
  addEventListener("storage", (it) => {
    if (it.key === OWN && it.newValue !== null) desk.sharesOwn(JSON.parse(host.shared.heard(OWN, JSON.stringify(desk.own))) as Own);
  });
  addEventListener("pagehide", () => void desk.saveAll());
}

/** A session, and then the agent of it that was entered, such as `2.1`. */
const SESSION = /^\/s\/([0-9A-Z]{26})(?:\/(\d+(?:\.\d+)*))?$/;

/** Give each session an address of its own, and open the one that the address names. */
export function follows(place: Place) {
  const { desk } = place;
  const [, asked, agent] = SESSION.exec(location.pathname) ?? [];
  let isOpen = !asked;
  /** The agent that is still to be entered. The address names it until then. */
  let waits = agent ?? null;
  if (asked) {
    const stop = desk.subscribe(() => {
      if (!desk.isListed) return;
      stop();
      isOpen = true;
      place.open(asked);
      if (agent) enters(agent);
    });
  }
  /** The agents are known only a moment after the session is open. Nothing happens when the owner went elsewhere until then. */
  const enters = (id: string) => {
    const at = place.conversation;
    if (!at || at.session !== asked) return void (waits = null);
    let wasTried = false;
    const ends = () => {
      stop();
      waits = null;
    };
    const look = () => {
      if (place.view !== at) return ends();
      if (at.agents.some((it) => it.id === id)) {
        ends();
        place.enter(id);
      } else if (at.stage.is === "stored" && !wasTried) {
        // One that only is read has to be opened for that.
        wasTried = true;
        at.again();
      } else if (at.hasListed) {
        // There is none. One that gets this ID later is another one.
        ends();
        show();
      }
    };
    const stop = at.subscribe(look);
    look();
  };
  const show = () => {
    const at = place.conversation;
    const inside = place.agent?.inside?.id ?? (at?.session === asked ? waits : null);
    const path = at?.session && !at.isBlank ? `/s/${at.session}${inside ? `/${inside}` : ""}` : "/";
    if (isOpen && location.pathname !== path) history.replaceState(history.state, "", path + location.search);
  };
  // The address from before the settings can be that of another session.
  addEventListener("popstate", show);
  let stops = () => {};
  let last = place.conversation;
  place.subscribe(() => {
    if (place.conversation !== last) {
      stops();
      last = place.conversation;
      stops = last?.subscribe(show) ?? (() => {});
    }
    show();
  });
}
