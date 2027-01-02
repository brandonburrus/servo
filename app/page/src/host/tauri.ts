import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { Given } from "../model/attach";
import type { Chromium, Told } from "../model/browser/views";
import type { Host, Notice, Standing, StoreFile } from "../model/host";
import type { Look, LookChange } from "../model/look";
import type { Brought, PanelHost, Shows } from "../model/quick";
import type { KeyRefusal } from "../model/shortcut";
import { Problem, within } from "../model/server";
import type { Heard, Pty, Shells } from "../model/terminals";
import { viewAt } from "./view-at";

/** So long the last lines may take to be sent, in milliseconds. */
const LETS_GO = 2000;

type Said = { lines: string[] } | { over: string };

/** The Tauri shell, which runs `servo rpc` and keeps the files. */
export class TauriHost implements Host {
  readonly frame = convertFileSrc("", "servo-canvas");
  /** Whether the login shell gave its environment. */
  shellAnswered = true;
  /** One line after the other, because two calls may overtake each other. */
  private sending: Promise<unknown> = Promise.resolve();
  /** Counts the ones that were started, as a line for one of them is for no other. */
  private started = 0;

  async start(heard: (lines: string[]) => void, over: (said: string) => void) {
    this.started += 1;
    // One that takes nothing any more may hold up what was sent to it.
    this.sending = Promise.resolve();
    const channel = new Channel<Said>();
    channel.onmessage = (it) => ("lines" in it ? heard(it.lines) : over(it.over));
    try {
      Object.assign(this.shells, { shell: await invoke<string>("terminal_shell") });
      this.shellAnswered = await invoke<boolean>("start", { heard: channel });
    } catch (error) {
      const [message, ...hint] = String(error).split(". ");
      throw new Problem(message!, hint.join(". ") || undefined);
    }
  }
  live = (port: number) => `${convertFileSrc("live.html", "servo-canvas")}?port=${port}`;
  view = viewAt(convertFileSrc("view.html", "servo-canvas"));
  reachesSites(sites: string[]) {
    return invoke<void>("reach_sites", { sites });
  }
  reaches(address: string) {
    return invoke<void>("reach_canvas", { address });
  }
  send(line: string) {
    // When it can't be sent, `servo rpc` has ended, and `over` says so.
    const mine = this.started;
    this.sending = this.sending.then(() => (mine === this.started ? invoke("send", { line }) : undefined)).catch(() => {});
  }
  async close() {
    await within(LETS_GO, this.sending);
    await invoke("close");
  }
  kill() {
    void invoke("end");
  }
  read(name: StoreFile) {
    return invoke<string | null>("read", { name });
  }
  write(name: StoreFile, text: string) {
    return invoke<void>("write", { name, text });
  }
  chooseFolder() {
    return invoke<string | null>("choose_folder");
  }
  opened() {
    return invoke<string[]>("opened");
  }
  chooseSave(name: string) {
    return invoke<string | null>("choose_save", { name });
  }
  saved(out: string) {
    return invoke<string>("saved", { out });
  }
  async chooseFiles() {
    return (await invoke<string[]>("choose_files")).map((path) => ({ path }));
  }
  copiedFiles() {
    return invoke<string[]>("copied_files");
  }
  drops(heard: (files: Given[]) => void, over: (isOver: boolean) => void) {
    const view = getCurrentWebviewWindow();
    const stops = [
      // Text that is dragged comes without paths.
      view.listen<{ paths: string[] }>("tauri://drag-enter", (it) => over(it.payload.paths.length > 0)),
      view.listen("tauri://drag-leave", () => over(false)),
      view.listen<{ paths: string[] }>("tauri://drag-drop", (it) => {
        over(false);
        heard(it.payload.paths.map((path) => ({ path })));
      }),
    ];
    return () => stops.forEach((stop) => void stop.then((it) => it()));
  }
  drag(path: string) {
    void invoke("drag", { path }).catch(() => {});
  }
  openLink(url: string) {
    void invoke("open_link", { url });
  }
  reveal(path: string) {
    void invoke("reveal", { path });
  }
  edit(path: string) {
    void invoke("edit", { path });
  }
  picks(heard: (name: string) => void) {
    // Only what this window is told, and not what another one is.
    const at = getCurrentWebviewWindow();
    void at.listen<string>("picked", (it) => heard(it.payload));
    // The page can have the focus already when the window gets it, and then hears nothing itself.
    let last = 0;
    const active = () => {
      if (Date.now() - last > 500) heard("active");
      last = Date.now();
    };
    window.addEventListener("focus", active);
    void at.listen("tauri://focus", active);
  }
  async look(heard: (look: Look) => void) {
    await getCurrentWebviewWindow().listen<Look>("look", (it) => heard(it.payload));
    return await invoke<Look>("look");
  }
  fills(heard: (isFull: boolean) => void) {
    void getCurrentWebviewWindow().listen<boolean>("full", (it) => heard(it.payload));
  }
  prefer(change: LookChange) {
    return invoke<void>("prefer", { change }).catch(() => {});
  }
  fonts() {
    return invoke<{ text: string[]; code: string[] }>("fonts");
  }
  openSettings(page?: string) {
    void invoke("open_settings", { page });
  }
  async opens(heard: (page: string | null) => void) {
    await getCurrentWebviewWindow().listen<string | null>("opens", (it) => heard(it.payload));
    // It can have been opened before the page could hear of it.
    const page = await invoke<string | null>("settings_opened");
    if (page !== null) heard(page);
  }
  notifying() {
    return invoke<Standing | null>("notifying");
  }
  allowNotices() {
    return invoke<Standing | null>("allow_notices");
  }
  noticeSettings() {
    void invoke("notice_settings");
  }
  microphoneSettings() {
    void invoke("microphone_settings");
  }
  notify(notice: Notice) {
    void invoke("notify", { notice });
  }
  withdraw(id: string) {
    void invoke("withdraw", { id });
  }
  acted(heard: (id: string, act: string | null, text?: string) => void) {
    void getCurrentWebviewWindow().listen<{ id: string; act: string | null; text?: string }>("acted", ({ payload: it }) => heard(it.id, it.act, it.text));
  }
  fronts(heard: (isFront: boolean) => void) {
    const at = getCurrentWebviewWindow();
    void at.listen("tauri://focus", () => heard(true));
    void at.listen("tauri://blur", () => heard(false));
    heard(document.hasFocus());
  }
  show() {
    void invoke("show");
  }
  drawn(isPainted: boolean) {
    void invoke("drawn", { isPainted });
  }
  writeMessage(text: string) {
    void invoke("write_message", { text });
  }
  settingsChanged() {
    void invoke("settings_changed");
  }
  readonly chromium: Chromium = {
    start: async (proxy, heard) => {
      const channel = new Channel<Told>();
      channel.onmessage = heard;
      await invoke("browser_start", { proxy, heard: channel });
    },
    open: (open) => invoke<void>("browser_open", { open }),
    send: (tab, messages) => void this.drives("browser_send", { tab, messages }),
    place: (tab, place) => void this.drives("browser_place", { tab, place }),
    close: (tab) => void this.drives("browser_close", { tab }),
    take: (tab, id, isTaken) => void this.drives("browser_take", { tab, id, isTaken }),
  };
  /** One call after the other here too. */
  private driving: Promise<unknown> = Promise.resolve();
  private drives(name: string, given: Record<string, unknown>) {
    this.driving = this.driving.then(() => invoke(name, given)).catch(() => {});
  }
  readonly panel: PanelHost = {
    tell: (said) => invoke<void>("pass_on", { said }).catch(() => {}),
    told: (heard) => void getCurrentWebviewWindow().listen("told", (it) => heard(it.payload)),
    bar: (needs, isWorking) => void invoke("menu_bar", { needs, isWorking }),
    opens: async (heard) => void (await getCurrentWebviewWindow().listen<Shows | null>("opens", (it) => heard(it.payload))),
    brings: (heard) => void getCurrentWebviewWindow().listen("brought", () => heard()),
    brought: () => invoke<Brought | null>("brought"),
    open: () => void invoke("quick_open"),
    hide: () => void invoke("quick_hide"),
    records: (isOn) => void invoke("quick_records", { isOn }),
    takeKey: (key) => invoke<KeyRefusal | null>("quick_key", { key }),
  };
  readonly shells: Shells = {
    shell: "zsh",
    open: async (folder, columns, rows, heard): Promise<Pty> => {
      const id = (this.lastShell += 1);
      const channel = new Channel<ArrayBuffer | Exclude<Heard, Uint8Array>>();
      channel.onmessage = (it) => heard(it instanceof ArrayBuffer ? new Uint8Array(it) : it);
      await invoke("terminal_open", { id, folder, columns, rows, heard: channel });
      // Keys that overtake each other would be another word.
      let writing: Promise<unknown> = Promise.resolve();
      const call = (name: string, given: object = {}) => void invoke(name, { id, ...given }).catch(() => {});
      return {
        write: (text) => void (writing = writing.then(() => invoke("terminal_write", { id, text })).catch(() => {})),
        taken: () => call("terminal_taken"),
        resize: (columns, rows) => call("terminal_resize", { columns, rows }),
        close: () => call("terminal_close"),
      };
    },
  };
  private lastShell = 0;
  quit() {
    void invoke("quit");
  }
}
