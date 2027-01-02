import { Channel, invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { Given } from "../model/attach";
import type { Host, Notice, Standing, StoreFile } from "../model/host";
import type { Look, LookChange } from "../model/look";
import { Problem, within } from "../model/server";
import type { Heard, Pty, Shells } from "../model/terminals";

/** So long the last lines may take to be sent, in milliseconds. */
const LETS_GO = 2000;

type Said = { lines: string[] } | { over: string };

/** The Tauri shell, which runs `servo rpc` and keeps the files. This is what it has on every system. */
export class TauriHost implements Host {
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
  // Nothing shows a notice here, unless a system has its own way.
  notifying(): Promise<Standing | null> {
    return Promise.resolve(null);
  }
  allowNotices(): Promise<Standing | null> {
    return Promise.resolve(null);
  }
  noticeSettings() {}
  notify(_: Notice) {}
  withdraw(_: string) {}
  acted(_: (id: string, act: string | null, text?: string) => void) {}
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
