import type * as Servo from "servo-protocol";
import type { Attached } from "./attach";

export const bytesOf = (base64: string) => Uint8Array.from(atob(base64), (it) => it.charCodeAt(0));

/** No side of a picture for the model is longer, since its provider would only make it smaller. */
export const PICTURE_MOST = 1568;

/** A picture of `box` on a page as a PNG, and the places in it that nobody else may see. */
export interface Shot {
  data: string;
  box: { x: number; y: number; width: number; height: number };
  covers: { x: number; y: number; width: number; height: number }[];
}

/** `shot` in base64 without what nobody else may see, no larger than a model takes, and with what `draws` on it. */
export async function covered({ data, box, covers }: Shot, type: "image/png" | "image/jpeg", draws?: (ink: CanvasRenderingContext2D) => void): Promise<string> {
  const image = await createImageBitmap(new Blob([bytesOf(data)], { type: "image/png" }));
  const fits = Math.min(1, PICTURE_MOST / Math.max(image.width, image.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(image.width * fits));
  canvas.height = Math.max(1, Math.round(image.height * fits));
  const ink = canvas.getContext("2d")!;
  ink.drawImage(image, 0, 0, canvas.width, canvas.height);
  image.close();
  ink.scale(canvas.width / box.width, canvas.height / box.height);
  ink.fillStyle = "#777";
  for (const it of covers) ink.fillRect(it.x, it.y, it.width, it.height);
  draws?.(ink);
  return canvas.toDataURL(type, 0.85).replace(/^[^,]*,/, "");
}

/** The addresses of pictures that this window holds. They go when nothing has the picture any more. */
const urls = new WeakMap<Attached, string>();
const gone = new FinalizationRegistry<string>((url) => URL.revokeObjectURL(url));

/** Where the page finds the picture `it`. */
export function urlOf(it: Attached): string | null {
  if (it.is !== "picture" || !it.data) return null;
  const known = urls.get(it);
  if (known) return known;
  const url = URL.createObjectURL(new Blob([bytesOf(it.data)], { type: it.media ?? "" }));
  urls.set(it, url);
  gone.register(it, url);
  return url;
}

interface Known {
  url: string | null;
  asked: Promise<string | null>;
  /** The one that was sent from here, which has the address. */
  of?: Attached | undefined;
}

/** How many pictures of sent messages stay in memory, for a conversation. */
const MOST = 40;

/** The pictures of the messages of a session. */
export class Pictures {
  /** The one that was asked for last is at the end. */
  private known = new Map<string, Known>();

  constructor(private readonly read: (part: { blob: string; offset: number }) => Promise<Servo.BlobPart>) {}

  /** One that is there already, so that nothing has to wait for it. */
  now(blob: string): string | null {
    return this.known.get(blob)?.url ?? null;
  }

  /** `it` was sent, and Servo names it `blob`. */
  put(blob: string, it: Attached) {
    const url = urlOf(it);
    if (url) this.keep(blob, { url, asked: Promise.resolve(url), of: it });
  }

  /** Where the page finds it, or nothing when it can't be read. */
  of(blob: string, media: string): Promise<string | null> {
    const known = this.known.get(blob);
    if (known) {
      this.known.delete(blob);
      this.known.set(blob, known);
      return known.asked;
    }
    const own: Known = { url: null, asked: this.load(blob, media) };
    this.keep(blob, own);
    void own.asked.then((found) => {
      own.url = found;
      // It may be there the next time.
      if (!found && this.known.get(blob) === own) this.known.delete(blob);
    });
    return own.asked;
  }

  private keep(blob: string, own: Known) {
    this.known.set(blob, own);
    for (const [old, it] of this.known) {
      if (this.known.size <= MOST) break;
      this.known.delete(old);
      // One that is drawn already stays as it is.
      if (!it.of) void it.asked.then((found) => found && URL.revokeObjectURL(found));
    }
  }

  private async load(blob: string, media: string): Promise<string | null> {
    try {
      const parts: Uint8Array<ArrayBuffer>[] = [];
      for (let offset: number | null | undefined = 0; offset != null; ) {
        const part: Servo.BlobPart = await this.read({ blob, offset });
        parts.push(bytesOf(part.data_b64));
        offset = part.next;
      }
      return URL.createObjectURL(new Blob(parts, { type: media }));
    } catch {
      return null;
    }
  }
}
