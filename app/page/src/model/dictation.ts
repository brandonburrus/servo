import type * as Servo from "servo-protocol";
import type { Host } from "./host";
import { Problem, type Server } from "./server";
import { Store } from "./store";

/** Where the words of a recording go. */
export interface Hearer {
  /** The microphone goes on, and the words go to where the caret is. */
  begins(): void;
  /** Show words where the recording began. It answers whether they still have a place. */
  says(settled: string, pending: string): boolean;
  /** Nothing more comes. Unless it `keeps` them, the words of this recording go again. */
  ends(keeps: boolean): void;
  /** Tell the owner what went wrong, or what they should know. */
  tells(problem: Problem, settings?: () => void): void;
}

/** `starts` until the microphone is on, and `settles` while the last words are worked out. */
export type Phase = "off" | "starts" | "listens" | "settles";

/** What the owner is asked before the first recording. */
export type Asks =
  | { is: "files"; files: Servo.VoiceFile[]; problem: Problem | null }
  | { is: "loads" }
  | { is: "ready" };

/** A button or key that is let go sooner than this was not held, in milliseconds. */
const HELD = 300;

/** How loud it is, apart from the rest, since it changes 20 times a second. */
export class Level extends Store {
  now = 0;
  set(now: number) {
    if (now === this.now) return;
    this.now = now;
    this.changed();
  }
}

/** Speech that becomes text in the message field. One recording is on at a time, as Servo has it. */
export class Dictation extends Store {
  phase: Phase = "off";
  /** Whether the model still loads, so that the first words take a while. */
  isLoading = false;
  /** When the microphone went on. */
  since = 0;
  asks: Asks | null = null;
  /** How far the download is, while there is one. */
  far: Servo.VoiceProgress | null = null;
  readonly level = new Level();

  private state: Servo.VoiceState | null = null;
  /** What has to be downloaded, as Servo last said. */
  private files: Servo.VoiceFile[] | null = null;
  private hearer: Hearer | null = null;
  /** What Servo has of a recording: nothing, one that was asked for, or one that is on. */
  private there: "none" | "asked" | "on" = "none";
  /** How to end the one that was asked for, once it is on. */
  private endsBy: "voice.stop" | "voice.cancel" | null = null;
  /** The one to begin once the last has ended. */
  private next: Hearer | null = null;
  /** When the button or key went down that the recording lasts as long as. */
  private held: number | null = null;
  /** Whether anything but silence was heard. */
  private hasHeard = false;
  /** Who is told of a download that nobody looks at. */
  private waits: Hearer | null = null;

  /** `isKnown` says whether the owner was told who can use the microphone, and `tell` says something beside the work. */
  constructor(private readonly server: Server, private readonly host: Host, private readonly tell: (text: string) => void) {
    super();
  }
  isKnown = false;

  /** Whether the field has a microphone, or `null` until Servo has said so. */
  get isThere(): boolean | null {
    if (this.host.isAway) return false;
    // What is on can be turned off, whatever was changed meanwhile.
    return this.isOn || (this.state && this.state.state !== "off" && this.state.state !== "unsupported");
  }
  get isOn() {
    return this.phase !== "off";
  }
  /** Whether the microphone is on for as long as the button is held. */
  get holds() {
    return (this.state?.state === "ready" || this.state?.state === "in_use") && !!this.state.holds;
  }

  read() {
    if (this.host.isAway) return;
    this.server.call("voice.status", {}, (it) => this.stands(it));
  }
  private stands(it: Servo.VoiceState | Problem) {
    // An older Servo, or one that has no place for it.
    this.state = it instanceof Problem ? { state: "off" } : it;
    if (this.state.state === "not_installed") this.files = this.state.files;
    if (this.state.state === "ready" && this.asks?.is === "files") this.asks = { is: "ready" };
    if (this.state.state === "off") this.stop();
    this.changed();
  }

  /** The microphone, or its key, was pressed. */
  press(hearer: Hearer, isHeld = false) {
    if (this.phase === "settles") return;
    if (this.isOn) return this.stop();
    if (this.far) return this.shows({ is: "loads" }, hearer);
    this.held = isHeld && this.holds ? performance.now() : null;
    const is = this.state?.state;
    // What was in use can be free by now, and says so if not.
    if (is === "ready" || is === "in_use") return this.isKnown ? this.begin(hearer) : this.shows({ is: "ready" }, hearer);
    if (!this.files) return;
    this.shows({ is: "files", files: this.files, problem: null }, hearer);
    // The terminal can have downloaded them meanwhile.
    this.read();
  }
  /** The button or key was let go, or may have been. */
  release() {
    const { held } = this;
    this.held = null;
    if (held === null || !this.isOn) return;
    if (performance.now() - held >= HELD) return this.stop();
    const { hearer } = this;
    this.cancel();
    hearer?.tells(SHORT);
  }

  private begin(hearer: Hearer) {
    this.phase = "starts";
    this.hasHeard = this.isLoading = false;
    this.since = Date.now();
    if (this.hearer !== hearer) hearer.begins();
    this.hearer = hearer;
    this.changed();
    if (this.there !== "none") {
      this.next = hearer;
      return;
    }
    this.there = "asked";
    const number = (this.starts += 1);
    this.server.call("voice.start", {}, (it) => {
      if (this.there !== "asked" || number !== this.starts) return;
      if (it instanceof Problem) {
        this.there = "none";
        this.endsBy = this.next = null;
        const { hearer } = this;
        this.over(true);
        return this.server.call("voice.status", {}, (now) => {
          this.stands(now);
          // Somebody removed them.
          if (this.files && this.state?.state === "not_installed" && hearer) this.shows({ is: "files", files: this.files, problem: null }, hearer);
          else hearer?.tells(it);
        });
      }
      this.there = "on";
      if (this.endsBy) this.end(this.endsBy);
      else if (this.phase === "starts") {
        this.phase = "listens";
        this.changed();
      }
    });
  }

  private starts = 0;

  private end(by: "voice.stop" | "voice.cancel") {
    this.endsBy = null;
    if (this.there === "on") this.server.call(by, {}, () => {});
    else if (this.there === "asked") this.endsBy = by;
  }

  /** Turn the microphone off. The last words still come. */
  stop() {
    if (this.phase !== "starts" && this.phase !== "listens") return;
    this.held = null;
    if (this.next) {
      // Servo never heard of this one.
      this.next = null;
      return this.over(true);
    }
    this.phase = "settles";
    this.changed();
    this.end("voice.stop");
  }
  /** Turn it off, and take back what this recording wrote. */
  cancel() {
    if (!this.isOn) return;
    this.next = null;
    this.over(false);
    this.end("voice.cancel");
  }
  /** Another field shows, so the words go on to `hearer`. */
  hands(from: Hearer, to: Hearer) {
    if (this.hearer !== from) return;
    this.hearer = to;
    this.stop();
  }

  private over(keeps: boolean) {
    const { hearer } = this;
    this.hearer = null;
    this.phase = "off";
    this.held = null;
    this.level.set(0);
    hearer?.ends(keeps);
    this.changed();
  }

  /** Servo ended, and its recording and download with it. */
  lost() {
    this.there = "none";
    this.endsBy = this.next = this.far = null;
    if (this.asks?.is === "loads") this.asks = null;
    if (this.isOn) this.over(true);
    this.changed();
  }

  told(method: string, params: unknown) {
    switch (method) {
      case "voice.text": {
        const { settled, pending } = params as Servo.VoiceText;
        if (!this.hears) return;
        if (settled || pending) this.hasHeard = true;
        // What it wrote in is gone.
        if (!this.hearer!.says(settled, pending)) this.cancel();
        return;
      }
      case "voice.level": {
        const { level, loading = false } = params as Servo.VoiceLevel;
        if (!this.hears || this.phase === "settles") return;
        this.hasHeard ||= level > 0;
        this.level.set(level);
        if (loading === this.isLoading) return;
        this.isLoading = loading;
        return this.changed();
      }
      case "voice.warning": {
        const { message, hint } = (params as Servo.VoiceWarned).warning;
        if (!this.hears) return;
        // macOS says nothing when it refuses the microphone, and gives silence.
        const { host } = this;
        this.hearer!.tells(new Problem(message, hint, "warning"), this.hasHeard || !host.microphoneSettings ? undefined : () => host.microphoneSettings!());
        return;
      }
      case "voice.ended": {
        const { problem } = params as Servo.VoiceEnded;
        const isOwn = this.hears;
        this.there = "none";
        this.endsBy = null;
        const { hearer, next } = this;
        if (isOwn) {
          this.over(true);
          if (problem) hearer!.tells(new Problem(problem.message, problem.hint));
        }
        this.next = null;
        if (next) this.begin(next);
        return;
      }
      case "voice.progress":
        // One that was stopped can still have said this.
        if (!this.far) return;
        this.far = params as Servo.VoiceProgress;
        return this.changed();
      default:
    }
  }
  /** Whether what Servo says is about the recording that is shown, and not one that was taken back. */
  private get hears() {
    return !!this.hearer && !this.next && this.there !== "none" && this.endsBy !== "voice.cancel";
  }

  // Before the first recording

  private shows(asks: Asks, hearer: Hearer) {
    this.held = null;
    this.asks = asks;
    this.waits = hearer;
    this.changed();
  }
  /** Close the dialog. A download goes on. */
  close() {
    this.asks = null;
    this.changed();
  }
  install() {
    if (this.asks?.is !== "files" || this.far) return;
    const { files } = this.asks;
    this.far = { bytes: 0, total: files.reduce((sum, it) => sum + it.bytes, 0) };
    this.asks = { is: "loads" };
    this.changed();
    const number = (this.installs += 1);
    this.server.call("voice.install", {}, (it) => {
      if (number !== this.installs || !this.far) return;
      this.far = null;
      const isSeen = this.asks?.is === "loads";
      if (it instanceof Problem) {
        if (isSeen) this.asks = { is: "files", files, problem: it };
        else this.waits?.tells(it);
      } else {
        this.state = { state: "ready", ...(this.state?.state === "ready" && this.state.holds ? { holds: true } : {}) };
        if (isSeen) this.asks = { is: "ready" };
        else this.tell("Dictation is ready");
      }
      this.changed();
      this.read();
    });
  }
  private installs = 0;
  /** What is here already stays for the next time. */
  stopInstall() {
    this.installs += 1;
    this.far = null;
    this.asks = null;
    this.changed();
    this.server.call("voice.cancel", {}, () => this.read());
  }
  /** The owner read who can use the microphone, and wants to speak. */
  start() {
    const { waits } = this;
    this.isKnown = true;
    void this.host.prefer({ hears: true });
    this.close();
    if (waits) this.press(waits);
  }
}

const SHORT = new Problem("Hold it to record", "You can change this with voice.record in Servo's config.", "warning");
