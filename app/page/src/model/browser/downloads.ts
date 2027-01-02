import type { Progress, Wanted } from "./views";

/** A larger one is stopped. */
export const LARGEST = 500_000_000;

/** So long after the owner clicked in a page, or sent it somewhere, a file that comes is what they asked for. */
export const ASKED_FOR = 10_000;

/** A file that a page gives, as the row under the page shows it. */
export interface Download {
  id: number;
  name: string;
  /** How many bytes are there. */
  got: number;
  /** How many there will be, when the site says so. */
  size: number | null;
  /** `asks` is one that the page gives by itself, before the owner said whether they want it. */
  is: "asks" | "loading" | "done" | "large" | "failed";
  /** It is for the owner, and goes where their downloads are. Any other is for the session. */
  isOwners?: boolean;
  /** Where it is, once all of it is there. */
  path?: string;
  /** Why it is not there. */
  why?: string;
}

/** A name that a site chose, on one line. */
export const nameOf = ({ name }: Wanted) => name.replace(/[\p{Cc}\p{Cf}]/gu, "").trim().slice(0, 120) || "download";

/** The downloads of one view that Chromium writes now, by its number for each. */
export class Writing {
  private all = new Map<number, (it: Progress) => void>();

  /** Hear how `id` goes on, until it is over. It answers what the file is called, or nothing when it was stopped. */
  follow(id: number, heard: (it: Progress) => void): Promise<string | null> {
    return new Promise((done) => {
      this.all.set(id, (it) => {
        heard(it);
        if (it.is === "loading") return;
        this.all.delete(id);
        done(it.is === "done" ? it.file : null);
      });
    });
  }
  hears(it: Progress) {
    this.all.get(it.id)?.(it);
  }
  /** Their view is gone. */
  end() {
    for (const [id, heard] of [...this.all]) heard({ id, got: 0, size: null, is: "stopped", file: "" });
  }
}
