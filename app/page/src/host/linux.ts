import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { type Notice, type OwnWindow, type Press, type Standing, closes } from "../model/host";
import { isOfApp } from "../model/keys";
import { APP_KEYS, pickOf } from "./browser";
import { TauriHost } from "./tauri";

declare global {
  interface Window {
    /** The shell puts it there before the page is read. */
    servoButtons?: Pick<OwnWindow, "left" | "right">;
  }
}

/** The shell on Linux. It has no menus and no title bar, so the page has the keys and draws the window's buttons. */
export class LinuxHost extends TauriHost {
  private readonly isSettings = new URLSearchParams(location.search).has("settings");
  readonly window: OwnWindow = {
    ...(this.isSettings ? closes(window.servoButtons!) : window.servoButtons!),
    press: (press) => this.press(press),
    grows: (heard) => void getCurrentWebviewWindow().listen<boolean>("maximized", (it) => heard(it.payload)),
  };

  // A desktop may show it on a locked screen, and none promises that all of it can be read.
  readonly tellsLittle = true;
  override notifying() {
    return invoke<Standing | null>("notifying");
  }
  override allowNotices() {
    return this.notifying();
  }
  override notify(notice: Notice) {
    void invoke("notify", { notice }).catch(() => {});
  }
  override withdraw(id: string) {
    void invoke("withdraw", { id });
  }
  override acted(heard: (id: string, act: string | null) => void) {
    void getCurrentWebviewWindow().listen<{ id: string; act: string | null }>("acted", ({ payload: it }) => heard(it.id, it.act));
  }

  closeWindow() {
    this.press("close");
  }

  readonly updates = {
    found: () => invoke<string | null>("update_found"),
    install: () => invoke<boolean>("update_install"),
  };
  override quit(again = false) {
    if (again) void invoke("start_again").finally(() => super.quit());
    else super.quit();
  }

  private press(press: Press | "fill" | "quit" | "heard") {
    void invoke("window_press", { press });
  }
  override picks(heard: (name: string) => void) {
    super.picks((name) => {
      // A page that says nothing is taken for one that hangs.
      if (name === "close") this.press("heard");
      heard(name);
    });
    window.addEventListener("keydown", (it) => {
      if (it.key === "F11") {
        it.preventDefault();
        this.press("fill");
        return;
      }
      // In a terminal a key belongs to what runs there.
      if ((it.target as Element).closest?.(".tscr") && !isOfApp(it, false)) return;
      const name = pickOf(it, false, APP_KEYS);
      if (!name) return;
      const own: Record<string, () => void> = { "close-window": () => this.press("close"), ...(this.isSettings ? { "close-tab": () => this.press("close") } : {}), quit: () => this.press("quit"), settings: () => this.openSettings() };
      // The settings have little that a key does, and what is for a conversation must not reach it from there.
      const does = own[name] ?? (this.isSettings && !name.startsWith("zoom-") ? undefined : () => heard(name));
      if (!does) return;
      it.preventDefault();
      it.stopPropagation();
      does();
    }, true);
  }
}
