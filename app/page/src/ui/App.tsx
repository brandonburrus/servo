import { Fragment, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { type Conversation, type Tab, canvasOf } from "../model/conversation";
import type { Desk } from "../model/desk";
import { withHint } from "../model/keys";
import { type Looks, rootOf } from "../model/look";
import type { Place } from "../model/place";
import { freshens } from "../model/themes";
import { QUESTION, SIDEBAR, roomFor, sideFor, sideMost } from "../model/room";
import { SILENT } from "../model/server";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { titleOf } from "../model/automations";
import { flowOf } from "../model/agents";
import { flowTitle } from "../model/flows";
import { suggestionTitle } from "../model/reflection";
import { useDrawn } from "./drawn";
import { useLight } from "./light";
import { TopGroup } from "./TopGroup";
import { TreeSide } from "./Tree";
import { lastInView } from "./FindInTalk";
import { AutomationDialogs } from "./AutomationDialogs";
import { Automations } from "./Automations";
import { Hall } from "./Hall";
import { Icon, PlainSpaces, SpaceIcon, Ui } from "./icons";
import { Diamond } from "./Agents";
import { Inspector } from "./Inspector";
import { JobList } from "./JobList";
import { Starting } from "./Starting";
import { MakeProject } from "./MakeProject";
import { ManageSheet } from "./ManageSheet";
import { isNaming, NameField } from "./NameField";
import { useBelow } from "./below";
import { dragEdge } from "./grip";
import { NewMenu } from "./NewMenu";
import { ProjectSheet } from "./ProjectSheet";
import { Palette } from "./Palette";
import { Panel } from "./Panel";
import { flash } from "./Parts";
import { OpenLink } from "./Rich";
import { Session } from "./Session";
import { Lights } from "./Lights";
import { WindowButtons } from "./WindowButtons";
import { Sidebar, stepSession } from "./Sidebar";
import { useZoomKey } from "./zoom";
import { StartPage } from "./Start";
import { places, slip } from "./slip";
import { UndoDialog } from "./UndoDialog";
import { FlowIcon } from "./OwnPages";
import { NewAutomation } from "./NewAutomation";
import { StartForm, Workflows } from "./Workflows";
import { Memories } from "./Memories";
import { pageIcon, pageNamed } from "./PagesMenu";
import { Reflection } from "./Reflection";
import { Usage } from "./Usage";
import { hasCommand, isCommand } from "../model/system";

/** What the app opens with again. */
const LAST = "session";

export function App({ desk, place, looks, shellAnswered }: {
  desk: Desk; place: Place; looks: Looks; shellAnswered: () => boolean;
}) {
  useStore(desk);
  const look = useStore(looks).now;
  const server = useStore(desk.server);
  const isLight = useLight();
  const [quits, setQuits] = useState<{ working: { id: string; name: string }[]; running: string[]; again?: boolean } | null>(null);
  const [isShut, setShut] = useState(false);
  const [isFinding, setFinding] = useState(false);
  const menu = useRef<Record<string, () => void>>({});
  const before = useRef<ReturnType<typeof places> | null>(null);
  // The panel belongs to a conversation. It can open by itself, so what it moves is measured before it is drawn.
  const at = useSyncExternalStore(place.subscribe, () => place.conversation);
  const project = useSyncExternalStore(place.subscribe, () => place.project);
  const inspects = useSyncExternalStore(place.subscribe, () => !!place.inspector);
  const isPanelOpen = useSyncExternalStore(at ? at.subscribe : nobody, () => !!at?.isPanelOpen);
  const isSideOpen = useSyncExternalStore(at ? at.slash.subscribe : nobody, () => !!at?.slash.isSideOpen);
  // The inspector has the place of the conversation and of what is beside it, which are as they were after it.
  const [hasPanel, hasQuestion] = [isPanelOpen && !inspects, isSideOpen && !inspects];
  const [isWide, setWide] = useState(false);
  const width = useSyncExternalStore(resized, () => window.innerWidth);
  const [column, setColumn] = useState(() => Number(localStorage.getItem("question")) || null);
  const [keepsSide, setKeeps] = useState(false);
  const [chosenSide, setSide] = useState(() => Number(localStorage.getItem("sidebar")) || null);
  const others = { window: width, hasPanel, isWide, question: hasQuestion ? { chosen: column } : null };
  const side = sideFor(others, chosenSide);
  const win = useRef<HTMLDivElement>(null);
  const dragSide = (event: React.PointerEvent) => {
    const most = sideMost(others);
    // Only what depends on the width is laid out while it is dragged, and nothing is drawn anew.
    dragEdge(event, side, (to) => {
      const next = Math.round(Math.min(most, Math.max(SIDEBAR.least, to)));
      win.current!.style.setProperty("--sw", `${next}px`);
      return next;
    }, (last) => {
      localStorage.setItem("sidebar", String(last));
      setSide(last);
    }, true);
  };
  const question = hasQuestion ? roomFor({ window: width, hasPanel, isWide, hasSide: !isShut, side, keepsSide, chosen: column }) : null;
  const hasSide = !isShut && !question?.tucks;
  // The owner's choice for the sidebar is for this question alone.
  useEffect(() => {
    if (!hasQuestion) setKeeps(false);
  }, [hasQuestion]);
  const showSide = (is: boolean) => {
    before.current = places();
    setShut(!is);
    if (is && hasQuestion) setKeeps(true);
  };
  const widen = (to: number | null) => {
    const next = to && Math.min(QUESTION.most, Math.max(QUESTION.least, to));
    if (next) localStorage.setItem("question", String(next));
    else localStorage.removeItem("question");
    setColumn(next);
  };
  const shape = `${hasPanel} ${question?.is} ${hasSide}`;
  const drawn = useRef({ at, shape });
  if (drawn.current.at === at && drawn.current.shape !== shape) before.current ??= places();
  drawn.current = { at, shape };
  const panelIs = (is: boolean, tab: Tab | null = null) => {
    if (is) place.leaveInspector();
    place.conversation?.showPanel(is, tab);
    if (!is) setWide(false);
  };
  const isOver = hasPanel && isWide;
  useLayoutEffect(() => {
    if (before.current) slip(before.current);
    before.current = null;
  }, [shape]);
  const flipSide = useRef(() => {});
  flipSide.current = () => showSide(!hasSide);
  const hasBegun = useRef(false);

  useEffect(() => {
    if (desk.handed.length && (hasBegun.current || desk.first)) void place.startsOpened();
    if (!desk.isListed || desk.first || hasBegun.current) return;
    hasBegun.current = true;
    if (desk.handed.length) void place.startsOpened().then((is) => is || begin());
    else begin();
  });
  const begin = () => {
    const last = localStorage.getItem(LAST);
    const { root } = place;
    // The first start leads to a session by itself.
    const isThere = place.conversation !== null;
    const isLast = looks.now.opens !== "new" && desk.items().some((it) => it.id === last);
    if (!isThere && last && isLast) place.open(last);
    else if (!isThere && root) place.new(root);
    if (!shellAnswered())
      place.conversation?.say(SILENT);
  };

  useEffect(() => {
    const leave = (again = false) => void desk.leave().finally(() => desk.host.quit(again));
    const acts: Record<string, () => void> = {
      new: () => place.newHere(), project: () => place.projects(true), folder: () => void place.chooseFolder(),
      opened: () => {
        // While the app starts, its window comes once there is something in it.
        if (desk.isRead) desk.host.show();
        void desk.readHanded();
      },
      back: () => place.move(-1), forward: () => place.move(1), card: () => place.toCard(), end: () => place.toEnd(),
      "next-session": () => stepSession(place, 1), "previous-session": () => stepSession(place, -1),
      rename: () => place.renames(), archive: () => place.archives(), export: () => place.exports(), delete: () => place.deletes(),
      "next-tab": () => stepTab(1, () => panelIs(true)), "previous-tab": () => stepTab(-1, () => panelIs(true)),
      "close-tab": () => closeTab() || desk.host.closeWindow?.(),
      stop: () => place.view?.stop(), sidebar: () => flipSide.current(), panel: () => panelIs(!!place.inspector || !place.conversation?.isPanelOpen), inspector: () => (place.inspector ? place.leaveInspector() : place.inspect()),
      changes: () => panelIs(true, "Changes"), files: () => panelIs(true, "Files"),
      pulls: () => place.conversation?.repository.isShown && panelIs(true, "Pull requests"),
      terminal: () => {
        const at = place.conversation;
        if (!at?.terminals) return;
        const hasKeys = !!document.activeElement?.closest(".tpane");
        panelIs(!(at.isPanelOpen && at.panelTab === "Terminal" && hasKeys), "Terminal");
        if (!at.isPanelOpen) place.toField();
      },
      annotate: () => {
        const at = place.conversation;
        const canvas = at?.isPanelOpen ? canvasOf(at.panelTab) : null;
        if (canvas !== null) return at!.canvases.marksWith(at!.canvases.toolOn(canvas) ? null : canvas);
        const browser = at?.browser;
        if (!browser?.canMark) return;
        browser.marksWith(browser.tool ? null : "element");
        if (browser.tool) panelIs(true, "Browser");
      },
      search: () => setFinding((it) => !it), sessions: () => place.openAll(),
      model: () => place.toMenu("Model"), effort: () => place.toMenu("Effort"), branches: () => place.conversation?.repository && place.toBranches(),
      automations: () => place.toPage({ is: "automations" }), workflows: () => place.toPage({ is: "workflows" }),
      reflection: () => place.toPage({ is: "reflection" }), memory: () => place.toPage({ is: "memory" }), usage: () => place.toPage({ is: "usage" }),
      settings: () => desk.takeSettings(),
      find: () => findText(place), "find-next": () => findNext(place, 1), "find-previous": () => findNext(place, -1),
      active: () => {
        desk.readSettings();
        desk.readGitHub();
        desk.readPulls();
        place.conversation?.changes.touch();
        place.conversation?.files.touch();
        void freshens(desk.server, looks);
      },
      // The sessions go on without the app, and only a terminal ends with it.
      close: () => {
        const running = desk.running.map((it) => it.name);
        desk.notices.goesOn(looks);
        if (running.length) setQuits({ working: [], running });
        else leave();
      },
      quit: () => {
        const { working } = desk;
        const running = desk.running.map((it) => it.name);
        if (working.length || running.length) setQuits({ working, running });
        else leave();
      },
    };
    place.quits = acts.quit!;
    place.restarts = () => {
      const running = desk.running.map((it) => it.name);
      if (running.length) setQuits({ working: [], running, again: true });
      else leave(true);
    };
    desk.goes = (session) => void place.open(session);
    desk.notices.opens = (session) => place.open(session);
    place.finds = (at, seq, text) => at.find.openAt(seq, text);
    menu.current = acts;
    desk.host.picks((name) => {
      if (name === "undo" || name === "redo") {
        // The menu takes the key, and the message field keeps its own steps.
        const at = document.activeElement;
        if (at?.matches(".mdin,.cm-content")) at.dispatchEvent(new KeyboardEvent("keydown", { key: "z", [hasCommand ? "metaKey" : "ctrlKey"]: true, shiftKey: name === "redo", bubbles: true, cancelable: true }));
        else document.execCommand(name);
      } else if (name.startsWith("write ")) place.writes(name.slice("write ".length));
      else if (!looks.zoom(name)) acts[name]?.();
    });
  }, [desk, place, looks]);
  useZoomKey(looks);

  useEffect(() => {
    // Before the message field, where Escape stops the turn.
    const close = (it: KeyboardEvent) => {
      if (it.key !== "Escape") return;
      const target = it.target as Element;
      // There it belongs to the program that runs.
      if (target.closest?.(".tscr")) return;
      // A dialog, a name that is being changed, and the search of the sidebar close themselves.
      if (document.querySelector("dialog[open]") || target.closest?.(".renm,.nfind")) return;
      const veil = [...document.querySelectorAll<HTMLElement>(".veil")].at(-1);
      const { hall } = place;
      if (!veil && hall && !target.closest?.("nav")) {
        if (!hall.back()) place.move(-1);
        it.preventDefault();
        it.stopPropagation();
        return;
      }
      if (!veil && place.page && !target.closest?.("nav")) {
        place.move(-1);
        it.preventDefault();
        it.stopPropagation();
        return;
      }
      const { inspector } = place;
      if (!veil && inspector && !target.closest?.(".slot.side")) {
        const { outer } = inspector;
        if (inspector.back()) { /* It had something to close. */ }
        else if (outer !== null) place.inspectAgent(outer);
        else place.leaveInspector();
        it.preventDefault();
        it.stopPropagation();
        return;
      }
      const next = veil || document.querySelector<HTMLElement>("[data-whole]") || inPanel();
      if (!next) return;
      it.preventDefault();
      it.stopPropagation();
      next.click();
    };
    window.addEventListener("keydown", close, true);
    return () => window.removeEventListener("keydown", close, true);
  }, []);

  const isStarting = !!desk.first && server.state.is !== "failed";
  useDrawn((isPainted) => desk.host.drawn(isPainted));
  const root = rootOf(look, isLight);
  return (
    <OpenLink.Provider value={(url) => desk.host.openLink(url)}>
      <PlainSpaces.Provider value={look.icons === false}>
      <TreeSide.Provider value={isOver && look.tree === "above" ? "left" : (look.tree ?? "right")}>
      <div className={root.className} onClick={flash} style={root.style as React.CSSProperties}>
        <div ref={win} className="win" style={{ position: "absolute", inset: 0, ["--sw" as string]: `${side}px` }}>
          <div className="base" aria-hidden style={{ position: "absolute", inset: 0 }} />
          {isStarting ? (
            <div className="in" style={{ position: "absolute", inset: 0, overflow: "hidden", display: "flex" }}><StartPage start={desk.first!} server={server} isShellSilent={!shellAnswered()} newProject={() => place.projects(true)} /></div>
          ) : desk.isLoading ? <Starting /> : (
            <div className="in" style={{ position: "absolute", inset: 0, overflow: "hidden", display: "flex" }}>
              <div className={`slot side ${hasSide ? "" : "shut"}`} style={{ flex: "none", position: "relative", zIndex: 2 }}>
                <Sidebar desk={desk} place={place} hide={() => showSide(false)} />
                <div className="grip end" onPointerDown={dragSide} onDoubleClick={() => {
                  localStorage.removeItem("sidebar");
                  setSide(null);
                }} />
              </div>
              <Main
                desk={desk} place={place} hasSide={hasSide} hasTips={look.tips !== false} isGone={isOver} show={() => showSide(true)}
                {...(at && !hasPanel && !inspects ? { showPanel: () => panelIs(true) } : {})}
              />
              {at && (
                <Panel
                  key={keyOf(at)} at={at} desk={desk} place={place} host={desk.host} isOpen={hasPanel} question={question} widen={widen} isWide={isOver} hasSide={hasSide} side={hasSide ? side : 0} look={JSON.stringify([isLight, look.mono, look.codeSize, look.zoom])} opensFormatted={look.markdown !== "source"}
                  showsIgnored={!!look.ignored} showIgnored={(is) => looks.set({ ignored: is || null })}
                  flipWide={() => setWide(!isWide)} hide={() => panelIs(false)}
                />
              )}
            </div>
          )}
        </div>
        <WindowButtons host={desk.host} />
        {isFinding && !isStarting && !desk.isLoading && <Palette place={place} acts={menu.current} close={() => setFinding(false)} />}
        <ManageSheet desk={desk} />
        <AutomationDialogs automations={desk.automations} removed={() => place.toPage({ is: "automations" })} />
        <StartForm desk={desk} place={place} />
        <NewAutomation desk={desk} place={place} />
        {project && <ProjectSheet project={project} close={() => place.projects(false)} />}
        {at && <UndoDialog key={keyOf(at)} at={at} />}
        {quits && <Quit {...quits} desk={desk} close={() => setQuits(null)} />}
      </div>
      </TreeSide.Provider>
      </PlainSpaces.Provider>
    </OpenLink.Provider>
  );
}

const nobody = () => () => {};
const resized = (heard: () => void) => {
  window.addEventListener("resize", heard);
  return () => window.removeEventListener("resize", heard);
};

/** Where the text is that can be searched in the side panel. */
const IN_PANEL = ".slot.panel:not(.shut) .pane:not(.hid) [data-sought]";
/** When the owner last clicked or typed in the conversation and in the side panel. */
const used = { talk: 0, panel: 0 };
for (const kind of ["pointerdown", "keydown"] as const)
  addEventListener(kind, (event) => {
    // The key that opens the search says nothing of where to look.
    if (!(event.target instanceof Element) || (event instanceof KeyboardEvent && (isCommand(event) || ["Meta", "Control"].includes(event.key)))) return;
    if (event.target.closest(".slot.panel")) used.panel = performance.now();
    else if (event.target.closest("main")) used.talk = performance.now();
  }, true);

/** Whether the owner works in the side panel. A web page there has the keyboard for itself, and the page of the app has none then. */
function isInPanel(): boolean {
  const panel = document.querySelector(".slot.panel:not(.shut)");
  const on = document.activeElement;
  if (!panel || document.querySelector("dialog[open]")) return false;
  if (on && on !== document.body) return panel.contains(on);
  return used.panel > used.talk || (!document.hasFocus() && !!panel.querySelector(".web"));
}
const visible = (css: string) => [...document.querySelectorAll<HTMLElement>(`.slot.panel:not(.shut) ${css}`)].filter((it) => it.getClientRects().length);
/** Close the tab that the owner works in: a file, a terminal or a web page, and then the tab of the panel around it. It says whether there was one. */
function closeTab(): boolean {
  const close = isInPanel() && (visible(".tabrow .tmt.on .tbx")[0] ?? visible(".ptop .cvx")[0]);
  if (!close) return false;
  close.click();
  used.panel = performance.now();
  return true;
}
/** Show the tab that is `by` further: among the files, terminals or web pages that the owner works in, or else the tabs of the panel. */
function stepTab(by: 1 | -1, open: () => void) {
  if (!document.querySelector(".slot.panel:not(.shut)")) return open();
  const inner = isInPanel() ? visible(".tabrow .tmt") : [];
  const all = inner.length > 1 ? inner : visible(".ptop .tabs>.sg");
  const next = all[(all.findIndex((it) => it.matches(".on")) + by + all.length) % all.length];
  (next?.querySelector<HTMLElement>(".tbn") ?? next)?.click();
}

/** Where the pointer is, while it is over the window. */
let pointer: { x: number; y: number } | null = null;
addEventListener("pointermove", (event) => { pointer = { x: event.clientX, y: event.clientY }; }, { capture: true, passive: true });
document.documentElement.addEventListener("pointerleave", () => { pointer = null; });
const isOver = (area: string) => !!pointer && !!document.elementFromPoint(pointer.x, pointer.y)?.closest(area);

/** Whether a search is for the text in the side panel: it is the one used last, or there is no other. */
const isInFile = (at: Conversation, isAlone: boolean) =>
  !!document.querySelector(IN_PANEL) && (isAlone || !!document.querySelector(".slot.panel.wide") || Math.max(used.panel, at.files.shownAt) > used.talk);

function findNext(place: Place, by: 1 | -1) {
  const at = place.conversation;
  if (at?.inFile.isOpen && isInFile(at, !place.view?.find.isOpen)) at.inFile.go(by);
  // There the newest is the first.
  else place.view?.find.go(by);
}

/** Give the keyboard to a search that is there already. */
function toSearch(field: HTMLInputElement | null) {
  field?.focus();
  field?.select();
  return !!field;
}

/** Open the search of what is under the pointer, or else of what was used last. A dialog and the inspector have their own. */
function findText(place: Place) {
  const at = place.view;
  if (document.querySelector(".pal")) return;
  const dialog = [...document.querySelectorAll("dialog[open]")].at(-1);
  if (dialog) return void toSearch(dialog.querySelector("[data-find]"));
  if (isOver(".side1")) return void toSearch(document.querySelector(".side1 [data-find]"));
  if (place.hall || place.page) return void toSearch(document.querySelector(".hall [data-find]"));
  if (isOver(".flc") && toSearch(document.querySelector(".slot.panel:not(.shut) .pane:not(.hid) .flc [data-find]"))) return;
  if (place.inspector) return void toSearch(document.querySelector(".itb [data-find]"));
  const inPanel = place.conversation;
  if (isOver(".slot.panel") && document.querySelector(IN_PANEL)) used.panel = performance.now();
  else if (isOver("main") && at && !at.isBlank) used.talk = performance.now();
  // A table has its own search, which leaves only the rows that have it.
  const filter = document.querySelector<HTMLInputElement>(".slot.panel:not(.shut) .pane:not(.hid) [data-filter]");
  if (filter && !document.querySelector(IN_PANEL) && (isOver(".slot.panel") || !at || at.isBlank || (!isOver("main") && Math.max(used.panel, inPanel?.files.shownAt ?? 0) > used.talk))) return void toSearch(filter);
  if (inPanel && isInFile(inPanel, !at || at.isBlank)) {
    // An editor has a selection of its own, and draws it itself.
    const text = document.querySelector<HTMLElement>(`${IN_PANEL}.cme`) ? inPanel.files.selected : getSelection()?.toString().trim() ?? "";
    return inPanel.inFile.open(text.length < 200 && !text.includes("\n") ? text : "");
  }
  if (!at || at.isBlank || document.querySelector(".slot.panel.wide")) return;
  const picked = getSelection()?.toString().trim() ?? "";
  at.find.open(lastInView(), picked.length < 200 && !picked.includes("\n") ? picked : "");
}

/** What Escape closes beside the conversation, before it gets to the message field: a side question, the picked lines, then the whole window. */
function inPanel(): HTMLElement | null {
  const panel = document.querySelector<HTMLElement>(".slot.panel:not(.shut)");
  const focus = document.activeElement;
  const question = document.querySelector<HTMLElement>(".aside.on");
  // What is picked in the panel beside it goes first when the keyboard is there, and a dialog over it and the list of the message field do too.
  const picked = panel?.contains(focus) && panel.querySelector<HTMLElement>(".pane:not(.hid) [data-clear]");
  if (question && picked) return focus?.matches(".selbar input") ? null : picked;
  if (question && !document.querySelector("dialog[open],.lst.open")) return question.querySelector<HTMLElement>("[data-hide]");
  const isWide = !!panel?.matches(".wide");
  // The field of a comment closes itself first.
  if (!panel || focus?.matches(".selbar input") || !(isWide || panel.contains(focus))) return null;
  return panel.querySelector<HTMLElement>("[data-clear]") ?? (isWide ? panel.querySelector<HTMLElement>("[data-wide]") : null);
}

function Main({ desk, place, hasSide, hasTips, isGone, show, showPanel }: {
  desk: Desk; place: Place; hasSide: boolean; hasTips: boolean; isGone: boolean; show: () => void; showPanel?: () => void;
}) {
  useStore(place);
  const at = place.conversation;
  const { hall, page, view, inspector } = place;
  const { state } = desk.server;
  useEffect(() => {
    if (at?.session && !at.isBlank) localStorage.setItem(LAST, at.session);
  });
  return (
    <main className={isGone ? "gone" : ""} style={{ flex: 1, minWidth: 0, position: "relative" }}>
      {state.is === "failed" ? (
        <Page title={state.problem.message} text={state.problem.hint} {...(state.isOther ? {} : { act: "Try again", press: () => void desk.server.start() })} />
      ) : page ? <OwnPage key={page.is} {...{ desk, place, page }} />
      : hall ? <Hall key={keyOf(hall)} hall={hall} desk={desk} place={place} />
      : view && (
        <>
          {/* It stays as it is behind the inspector, so that it is where it was after it. */}
          <div style={inspector ? { display: "contents", visibility: "hidden" } : { display: "contents" }} inert={!!inspector}>
            <Session key={keyOf(view)} at={view} desk={desk} place={place} hasSide={hasSide} hasTips={hasTips} />
          </div>
          {inspector && <Inspector key={`steps ${keyOf(inspector)}`} it={inspector} place={place} />}
        </>
      )}
      <Header {...{ desk, place, hasSide, show, ...(showPanel ? { showPanel } : {}) }} />
      {at && <JobList key={`jobs ${keyOf(at)}`} at={at} place={place} />}
    </main>
  );
}

function OwnPage({ desk, place, page }: { desk: Desk; place: Place; page: NonNullable<Place["page"]> }) {
  switch (page.is) {
    case "automations": return <Automations desk={desk} place={place} name={page.name ?? null} />;
    case "workflows": return <Workflows desk={desk} place={place} of={page.name ? { name: page.name, cwd: page.cwd ?? null } : null} />;
    case "reflection": return <Reflection desk={desk} place={place} one={page.one ?? null} />;
    case "memory": return <Memories desk={desk} place={place} />;
    case "usage": return <Usage desk={desk} />;
  }
}

const keys = new WeakMap<object, number>();
let lastKey = 0;
/** One view for each conversation, also when it gets its ID. */
const keyOf = (it: object) => {
  if (!keys.has(it)) keys.set(it, (lastKey += 1));
  return keys.get(it)!;
};

/** Leads to the browser while the side panel is closed, once Servo began to use it. */
function NewBrowser({ at }: { at: Conversation }) {
  return useStore(at).hasNewBrowser && (
    <button type="button" className="brp" title="Servo uses the browser" onClick={() => at.opensFirst()}><Ui of="globe" size={15} />Browser</button>
  );
}

function Header({ desk, place, hasSide, show, showPanel }: {
  desk: Desk; place: Place; hasSide: boolean; show: () => void; showPanel?: () => void;
}) {
  const at = place.conversation;
  const { hall, page } = place;
  const [isNewOpen, setNew] = useState(false);
  const plus = useRef<HTMLButtonElement>(null);
  return (
    <header
      className="strip" data-tauri-drag-region
      style={{ position: "absolute", top: 0, left: 0, right: 0, height: "var(--strip)", boxSizing: "border-box", padding: "0 calc(14px + var(--ends)) 0 14px", display: "flex", alignItems: "center", gap: 8 }}
    >
      <span className={hasSide ? "strip narrow" : "strip"} style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <span style={{ marginLeft: 12, display: "flex" }}><Lights margin={6} /></span>
        <span className="glass cap hist">
          <button type="button" className="ib" aria-label="Show the sidebar" title="Show the sidebar" onClick={show}><Icon of="SIDE" /></button>
          <button ref={plus} type="button" className="ib" aria-label="New" title="New session or project" aria-haspopup="menu" aria-expanded={isNewOpen} onClick={() => setNew(!isNewOpen)}><Icon of="PLUS" /></button>
        </span>
        {isNewOpen && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => setNew(false)} />}
        <NewMenu place={place} isOpen={isNewOpen} close={() => setNew(false)} button={() => plus.current} side="left" />
      </span>
      {(at || hall || page) && (
        <>
          <span className="glass cap hist">
            <button type="button" className="ib" aria-label="Back" title={withHint("Back", "back")} disabled={!place.canGoBack} onClick={() => place.move(-1)}><Icon of="BACK" /></button>
            <button type="button" className="ib" aria-label="Forward" title={withHint("Forward", "forward")} disabled={!place.canGoForward} onClick={() => place.move(1)}><Icon of="NEXT" /></button>
          </span>
          {page ? <PageTrail desk={desk} place={place} page={page} /> : hall ? <HallTrail desk={desk} hall={hall} /> : at && <Trail desk={desk} at={at} place={place} />}
        </>
      )}
      <span style={{ flex: 1 }} data-tauri-drag-region />
      {at && <TopGroup key={keyOf(at)} at={at} desk={desk} place={place} />}
      {place.inspector && <button type="button" className="glass br" title="Back to the conversation  esc" onClick={() => place.leaveInspector()}>Done</button>}
      {showPanel && (
        <span className="glass cap topanel">
          {at && <NewBrowser at={at} />}
          <button type="button" className="ib" aria-label="Show the side panel" title="Show the side panel" onPointerEnter={() => at?.readsAhead()} onClick={showPanel}><Icon of="PANEL" /></button>
        </span>
      )}
    </header>
  );
}

/** A part of the way to what is in view, which goes back there. */
interface Over { name: string; isAgent?: boolean; isShort?: boolean; go: () => void }

function Trail({ desk, at, place }: { desk: Desk; at: NonNullable<Place["conversation"]>; place: Place }) {
  useStore(at);
  const [isUp, setUp] = useState(false);
  const up = useRef<HTMLButtonElement>(null);
  const ups = useRef<HTMLDivElement>(null);
  useBelow(isUp, () => up.current, ups, "left");
  const manage = useStore(desk.manage);
  // The name of an agent is not the owner's to give.
  const id = at.isBlank || place.agent || place.inspector ? null : at.session;
  const renames = id !== null && manage.renames?.id === id && manage.renames.at === "title";
  const space = desk.space(at.root);
  const session = at.title ?? (at.isChat ? "New chat" : "New session");
  const { agent, inspector } = place;
  useSyncExternalStore(inspector ? inspector.subscribe : nobody, () => inspector?.version);
  const way = inspector?.way ?? [];
  const isAgent = inspector ? way.length > 0 : !!agent;
  const name = inspector ? spelled(way.at(-1)?.name ?? "Inspector") : agent ? spelled(agent.title ?? "Agent") : session;
  const info = agent && at.agents.find((it) => it.id === agent.inside?.id);
  const flow = info ? flowOf(info, at.agents) : null;
  // Where it is in: the session, the workflow that it works for, and the agents above the one that is shown.
  const over: Over[] = inspector ? [
    { name: session, go: () => place.enter(null) },
    ...(isAgent ? [{ name: "Inspector", go: () => place.inspectAgent("") }] : []),
    ...way.slice(0, -1).map((it) => ({ name: spelled(it.name), isAgent: true, go: () => place.inspectAgent(inspector.keyOf(it.at)) })),
  ] : agent ? [{ name: session, go: () => place.enter(null) }, ...(flow && !session.startsWith(flowTitle(flow.name)) ? [{ name: flowTitle(flow.name), isShort: true, go: () => place.toTab("Workflow") }] : []), ...agent.above.map((it) => ({ name: spelled(it.label), isAgent: true, go: () => place.enter(it.id) }))] : [];
  const middle = over.length > 1 ? "hide-m" : "";
  return (
    <>
      <nav aria-label="Breadcrumb" data-tauri-drag-region style={{ marginLeft: 4, display: "flex", alignItems: "center", gap: 7, minWidth: 0, fontSize: 14, lineHeight: "20px" }}>
        <SpaceIcon icon={space.icon ?? null} color={space.color ?? null} stroke={1.6} />
        <button type="button" className="crumb hide-s" title={at.isChat ? "All chats" : `All sessions of ${space.name}`} style={{ whiteSpace: "nowrap" }} onClick={() => place.openAll(at.root)}>
          {desk.nameOf(at.root)}
        </button>
        <span className="hide-s" style={{ flex: "none", color: "var(--dim)" }}><Icon of="CHEV" /></span>
        {over.map((it, n) => (
          <Fragment key={n}>
            <button type="button" className={`crumb cut ${it.isShort ? "fixed" : ""} ${middle}`} title={it.name} onClick={it.go}>{it.isAgent && <Diamond />}<span className="cut">{it.name}</span></button>
            <span className={middle} style={{ color: "var(--dim)" }}><Icon of="CHEV" /></span>
          </Fragment>
        ))}
        {over.length > 1 && (
          <>
            <button
              ref={up} type="button" className="crumb show-m" aria-label="Where this is" title="Where this is" aria-expanded={isUp}
              onClick={() => setUp(!isUp)}
            ><Icon of="MORE" /></button>
            <span className="show-m" style={{ color: "var(--dim)" }}><Icon of="CHEV" /></span>
          </>
        )}
        {isAgent && <Diamond />}
        {renames ? (
          <span style={{ position: "relative", display: "flex", width: 280, minWidth: 0 }}>
            <NameField name={name} label="Name of the session" done={(next) => {
              const isByKey = isNaming();
              void manage.renamed(id!, next);
              // Return and Escape go back to the message. A click went where it wanted.
              if (isByKey) requestAnimationFrame(() => place.toField());
            }} />
          </span>
        ) : (
          <h1
            className={inspector && !isAgent ? "" : "cut"} title={id ? `${name}\nDouble-click to rename` : name} style={{ margin: 0, fontSize: 14, fontWeight: 600, lineHeight: "20px" }}
            {...(id ? { onDoubleClick: () => manage.rename(id, "title") } : {})}
          >
            {name}
          </h1>
        )}
      </nav>
      {at.isChat && !at.isBlank && !agent && !inspector && <MakeProject at={at} place={place} />}
      {isUp && over.length > 1 && (
        <>
          <button type="button" className="veil" aria-label="Close" onClick={() => setUp(false)} />
          <div ref={ups} className="glass pop tl2 on" role="group" aria-label="Where this is" style={{ position: "absolute", top: 0, left: 0, minWidth: 180, borderRadius: 16, padding: 6, zIndex: 4 }}>
            {over.map((it, n) => (
              <button
                key={n} type="button" className="opt" style={{ paddingLeft: 10 + n * 14 }}
                onClick={() => {
                  setUp(false);
                  it.go();
                }}
              >{it.isAgent && <Diamond />}<span className="cut">{it.name}</span></button>
            ))}
          </div>
        </>
      )}
    </>
  );
}

function HallTrail({ desk, hall }: { desk: Desk; hall: NonNullable<Place["hall"]> }) {
  const { root } = useStore(hall);
  const all = "All sessions";
  return (
    <nav aria-label="Breadcrumb" data-tauri-drag-region style={{ marginLeft: 4, display: "flex", alignItems: "center", gap: 7, minWidth: 0, fontSize: 14, lineHeight: "20px" }}>
      <Ui of="layout-grid" color="var(--dim)" />
      {root && (
        <>
          <button type="button" className="crumb hide-s" title="Show every project" style={{ whiteSpace: "nowrap" }} onClick={() => hall.set({ root: null })}>{all}</button>
          <span className="hide-s" style={{ flex: "none", color: "var(--dim)" }}><Icon of="CHEV" /></span>
        </>
      )}
      <h1 className="cut" style={{ margin: 0, fontSize: 14, fontWeight: 600, lineHeight: "20px" }}>{root ? desk.space(root).name : all}</h1>
    </nav>
  );
}

function PageTrail({ desk, place, page }: { desk: Desk; place: Place; page: NonNullable<Place["page"]> }) {
  useStore(desk.automations);
  useStore(desk.reflection);
  const section = pageNamed(page.is);
  const title = ((): string | null => {
    if (page.is === "reflection" && page.one) {
      const it = desk.reflection.find(page.one);
      return it ? suggestionTitle(it) : "Suggestion";
    }
    if (page.is === "workflows" && page.name) return flowTitle(page.name);
    if (page.is !== "automations" || !page.name) return null;
    const it = desk.automations.find(page.name);
    return it ? titleOf(it) : spelled(page.name);
  })();
  return (
    <nav aria-label="Breadcrumb" data-tauri-drag-region style={{ marginLeft: 4, display: "flex", alignItems: "center", gap: 7, minWidth: 0, fontSize: 14, lineHeight: "20px" }}>
      {page.is === "workflows" ? <FlowIcon /> : page.is !== "automations" ? <span style={{ display: "flex", color: "var(--dim)" }}>{pageIcon(page.is)}</span> : <Ui of="alarm-clock" color="var(--accent)" />}
      {title && (
        <>
          <button type="button" className="crumb hide-s" title={page.is === "workflows" ? "See every workflow" : page.is === "automations" ? "See every automation" : `Back to ${section}`} onClick={() => place.toPage({ is: page.is })}>{section}</button>
          <span className="hide-s" style={{ flex: "none", color: "var(--dim)" }}><Icon of="CHEV" /></span>
        </>
      )}
      <h1 className="cut" title={title ?? section} style={{ margin: 0, fontSize: 14, fontWeight: 600, lineHeight: "20px" }}>{title ?? section}</h1>
    </nav>
  );
}

const Page = ({ title, text, act, press }: { title: string; text?: string | undefined; act?: string; press?: () => void }) => (
  <div className="page">
    <h2>{title}</h2>
    {text && <p>{text}</p>}
    {act && <button type="button" className="ch go" onClick={press}>{act}</button>}
  </div>
);

/** What becomes of the sessions that work. Closing the app ends none by itself. */
const NAMED = 5;
const namesOf = (all: string[]) => (all.length > NAMED ? [...all.slice(0, NAMED), `and ${all.length - NAMED} more`] : all);

function Quit({ working, running, again = false, desk, close }: {
  working: { id: string; name: string }[]; desk: Desk; close: () => void;
  /** What runs in terminals, which end with the app. */
  running: string[];
  /** The app starts once more after it. */
  again?: boolean;
}) {
  const own = useRef<HTMLDialogElement>(null);
  const isOne = working.length === 1;
  useEffect(() => own.current?.showModal(), []);
  const leave = () => void desk.leave().finally(() => desk.host.quit(again));
  const names = (all: string[]) => namesOf(all).map((it, at) => <span key={at} className="cut" style={{ display: "block" }}>{it}</span>);
  const inTerminals = `${running.length === 1 ? "A command" : `${running.length} commands`} in ${running.length === 1 ? "a terminal" : "your terminals"}`;
  if (!working.length)
    return (
      <dialog ref={own} className="quit" onClose={close} aria-label="Quit">
        <h2>{inTerminals} still {running.length === 1 ? "runs" : "run"}</h2>
        <p>{names(running)}</p>
        <div className="askb">
          <button type="button" className="ch lt" autoFocus onClick={() => own.current?.close()}>Cancel</button>
          <span style={{ flex: 1 }} />
          <button type="button" className="ch go" onClick={leave}>{again ? "Stop and Restart" : "Stop and Quit"}</button>
        </div>
      </dialog>
    );
  return (
    <dialog ref={own} className="quit" onClose={close} aria-label="Quit">
      <h2>{isOne ? "A session is still working" : `${working.length} sessions are still working`}</h2>
      <p>{names(working.map((it) => it.name))}</p>
      {running.length > 0 && <><p>{inTerminals} {running.length === 1 ? "stops" : "stop"} when the app quits:</p><p>{names(running)}</p></>}
      <div className="askb">
        <button type="button" className="ch lt" onClick={() => own.current?.close()}>Cancel</button>
        <span style={{ flex: 1 }} />
        <button type="button" className="ch lt" onClick={() => void desk.stop(working.map((it) => it.id)).then(leave)}>{isOne ? "Stop It" : "Stop Them"}</button>
        <button type="button" className="ch go" autoFocus onClick={leave}>{isOne ? "Leave It Working" : "Leave Them Working"}</button>
      </div>
    </dialog>
  );
}
