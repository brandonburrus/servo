import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { Chromium, Told } from "../model/browser/views";
import type { Notice, OwnApp, OwnApps, Standing } from "../model/host";
import type { Brought, PanelHost, Shows } from "../model/quick";
import type { KeyRefusal } from "../model/shortcut";
import { TauriHost } from "./tauri";
import { viewAt } from "./view-at";

type FoundApp = Omit<OwnApp, "icon"> & { icon: number[] };

/** The shell on a Mac, which has a Chromium, canvases, the menu bar, and notices. */
export class MacHost extends TauriHost {
  readonly frame = convertFileSrc("", "servo-canvas");
  live = (port: number) => `${convertFileSrc("live.html", "servo-canvas")}?port=${port}`;
  reaches(address: string) {
    return invoke<void>("reach_canvas", { address });
  }
  view = viewAt(convertFileSrc("view.html", "servo-canvas"));
  reachesSites(sites: string[]) {
    return invoke<void>("reach_sites", { sites });
  }
  drag(path: string) {
    void invoke("drag", { path }).catch(() => {});
  }
  /** The page takes a picture only from itself, so each icon gets an address here, once. */
  private readonly icons = new Map<string, string>();
  private readonly iconed = ({ icon, ...app }: FoundApp): OwnApp => {
    if (icon.length && !this.icons.has(app.path)) this.icons.set(app.path, URL.createObjectURL(new Blob([new Uint8Array(icon)], { type: "image/png" })));
    return { ...app, icon: this.icons.get(app.path) ?? null };
  };
  readonly apps: OwnApps = {
    list: async (added) => (await invoke<FoundApp[]>("apps", { added })).map(this.iconed),
    open: (path, folder) => invoke<void>("open_in", { path, folder }),
    choose: async () => {
      const app = await invoke<FoundApp | null>("choose_app");
      return app && this.iconed(app);
    },
  };
  closeWindow() {
    void invoke("close_window");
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
  readonly chromium: Chromium = {
    nears: () => void invoke("browser_nears"),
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
    bar: (needs, isWorking, hasBadge) => void invoke("menu_bar", { needs, isWorking, hasBadge }),
    opens: async (heard) => void (await getCurrentWebviewWindow().listen<Shows | null>("opens", (it) => heard(it.payload))),
    brings: (heard) => void getCurrentWebviewWindow().listen("brought", () => heard()),
    brought: () => invoke<Brought | null>("brought"),
    open: () => void invoke("quick_open"),
    hide: () => void invoke("quick_hide"),
    records: (isOn) => void invoke("quick_records", { isOn }),
    takeKey: (key) => invoke<KeyRefusal | null>("quick_key", { key }),
  };
}
