import { AnnotationMode, type PDFDocumentProxy, PDFDataRangeTransport, type PDFPageProxy, PDFWorker, PasswordResponses, type RenderTask, TextLayer, VerbosityLevel, getDocument } from "pdfjs-dist/legacy/build/pdf.mjs";
import type { Bytes } from "./bytes";
import { DOTS_MOST } from "./picture-size";

export type { PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";

/** So much is read of the file at once. */
const CHUNK = 256 * 1024;
/** One that says nothing for so long is given up, in milliseconds: a small file can be made to keep its reader busy for ever. */
const PATIENCE = 30_000;
/** A file can claim any number of pages. */
export const PAGES_MOST = 10_000;
/** WebKit draws no side that is longer. */
const SIDE_MOST = 16_384;
/** A canvas has at most so many dots, which is what WebKit draws. */
const CANVAS_MOST = 16_000_000;

/** What a PDF may need besides itself: letters that it names and does not have, and pictures in rare formats. */
class Kept {
  async fetch({ kind, filename }: { kind: string; filename: string }): Promise<Uint8Array> {
    const folder = kind === "cMapUrl" ? "cmaps" : "fonts";
    if (!/^[\w.-]+$/.test(filename)) throw new Error("No such file");
    const answer = await fetch(new URL(`pdf/${folder}/${filename}`, document.baseURI));
    if (!answer.ok) throw new Error(`There is no ${filename}`);
    return new Uint8Array(await answer.arrayBuffer());
  }
}

class Parts extends PDFDataRangeTransport {
  private isOver = false;
  constructor(private readonly bytes: Bytes, private readonly fails: (error: unknown) => void, private readonly heard: () => void) {
    super(bytes.size, null);
  }
  override requestDataRange(from: number, to: number) {
    this.bytes.read(from, to).then((it) => {
      // The file can have been closed while this was on its way.
      if (this.isOver) return;
      this.heard();
      this.onDataRange(from, it);
    }, this.fails);
  }
  override abort() {
    this.isOver = true;
  }
}

/** A PDF that is open. It is read in a worker of its own, page by page, and no script in it runs. */
export class Pdf {
  /** What was asked and has no answer yet. */
  private open = 0;
  private timer: ReturnType<typeof setInterval> | null = null;
  private unheard = 0;
  /** Called once, when the worker is stuck and was ended. */
  stuck: () => void = () => {};
  private constructor(private readonly it: PDFDocumentProxy, private readonly ends: () => void) {}

  /**
   * Wait for `asked`, and look meanwhile whether the worker still answers at all. How long something takes says nothing, because nothing is
   * drawn while the window is hidden.
   */
  async while<It>(asked: Promise<It>): Promise<It> {
    this.open += 1;
    this.timer ??= setInterval(() => {
      if (this.unheard === 2) {
        this.close();
        return this.stuck();
      }
      this.unheard += 1;
      this.it.getDestination("-").then(() => (this.unheard = 0), () => (this.unheard = 0));
    }, PATIENCE / 2);
    try {
      return await asked;
    } finally {
      this.open -= 1;
      if (!this.open) this.rests();
    }
  }
  private rests() {
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    this.unheard = 0;
  }

  /** `asks` gets a password that somebody typed, and hears whether the last one was wrong. */
  static open(bytes: Bytes, asks: (gives: (password: string) => void, wasWrong: boolean) => void): { ready: Promise<Pdf>; stop: () => void } {
    const port = new Worker(new URL("./pdf-worker.ts", import.meta.url), { type: "module", name: "pdf" });
    const worker = PDFWorker.create({ port, verbosity: VerbosityLevel.ERRORS });
    let fails: (error: unknown) => void = () => {};
    let timer: ReturnType<typeof setTimeout>;
    const again = () => {
      clearTimeout(timer);
      timer = setTimeout(() => fails(new Error("It takes too long to read.")), PATIENCE);
    };
    const range = new Parts(bytes, (error) => fails(error), again);
    const task = getDocument({
      range, worker, rangeChunkSize: CHUNK, disableAutoFetch: true, disableStream: true,
      enableXfa: false, useWasm: false, useWorkerFetch: false, maxImageSize: DOTS_MOST, verbosity: VerbosityLevel.ERRORS, stopAtErrors: false,
      BinaryDataFactory: Kept, cMapPacked: true, cMapUrl: "cmaps/", standardFontDataUrl: "fonts/", wasmUrl: new URL("pdf/pictures/", document.baseURI).href,
    } as Parameters<typeof getDocument>[0]);
    const stop = () => {
      clearTimeout(timer);
      range.abort();
      // One that is stuck never says that it is done.
      const ends = setTimeout(() => port.terminate(), 1000);
      void task.destroy().catch(() => {}).finally(() => {
        clearTimeout(ends);
        port.terminate();
      });
    };
    task.onPassword = (gives: (password: string) => void, reason: number) => {
      // Nobody types in a hurry.
      clearTimeout(timer);
      asks((password) => {
        again();
        gives(password);
      }, reason === PasswordResponses.INCORRECT_PASSWORD);
    };
    const ready = new Promise<Pdf>((done, no) => {
      fails = (error) => {
        stop();
        no(error);
      };
      port.onerror = () => fails(new Error("It can’t be read."));
      again();
      task.promise.then((it) => {
        clearTimeout(timer);
        done(new Pdf(it, stop));
      }, (error: unknown) => {
        clearTimeout(timer);
        no(error);
      });
    });
    return { ready, stop };
  }

  get count() {
    return Math.min(PAGES_MOST, this.it.numPages);
  }
  /** It says that it has more pages than are shown. */
  get isCut() {
    return this.it.numPages > PAGES_MOST;
  }
  page = (n: number): Promise<PDFPageProxy> => this.while(this.it.getPage(n));
  /** The page that a link in the file leads to. */
  async pageOf(to: unknown): Promise<number | null> {
    try {
      const place = typeof to === "string" ? await this.it.getDestination(to) : to;
      if (!Array.isArray(place)) return null;
      const first: unknown = place[0];
      return typeof first === "number" ? first + 1 : (await this.it.getPageIndex(first as Parameters<PDFDocumentProxy["getPageIndex"]>[0])) + 1;
    } catch {
      return null;
    }
  }
  close() {
    this.rests();
    this.ends();
  }
}

/** Draw `page` at `scale`. The canvas is whole once the promise is done. */
export function draws(page: PDFPageProxy, scale: number, dots = devicePixelRatio): { canvas: HTMLCanvasElement; done: Promise<void>; stop: () => void } {
  const plain = page.getViewport({ scale });
  const by = Math.min(dots, Math.sqrt(CANVAS_MOST / (plain.width * plain.height)), SIDE_MOST / plain.width, SIDE_MOST / plain.height);
  const viewport = page.getViewport({ scale: scale * by });
  const canvas = Object.assign(document.createElement("canvas"), { width: Math.max(1, Math.floor(viewport.width)), height: Math.max(1, Math.floor(viewport.height)) });
  const task: RenderTask = page.render({ canvas, viewport, annotationMode: AnnotationMode.ENABLE });
  return { canvas, done: task.promise, stop: () => task.cancel() };
}

/** Lay the words of `page` over it, so that they can be selected. `box` has `--total-scale-factor`. */
export async function wordsOver(page: PDFPageProxy, box: HTMLDivElement, isOver: () => boolean): Promise<void> {
  const textContentSource = await page.getTextContent();
  if (isOver()) return;
  box.replaceChildren();
  await new TextLayer({ textContentSource, container: box, viewport: page.getViewport({ scale: 1 }) }).render();
}

export interface PdfLink {
  /** From the left and the top, each as a part of the page. */
  box: { left: number; top: number; width: number; height: number };
  url: string | null;
  to: unknown;
}
/** The links of `page`. What else a PDF can have a press do is left out. */
export async function linksOf(page: PDFPageProxy): Promise<PdfLink[]> {
  const view = page.getViewport({ scale: 1 });
  const all = (await page.getAnnotations()) as { subtype?: string; rect: number[]; url?: string; dest?: unknown }[];
  return all.filter((it) => it.subtype === "Link" && (/^(?:https?|mailto):/i.test(it.url ?? "") || it.dest)).slice(0, 2000).map((it) => {
    const [x = 0, y = 0] = view.convertToViewportPoint(it.rect[0]!, it.rect[1]!) as number[];
    const [right = 0, bottom = 0] = view.convertToViewportPoint(it.rect[2]!, it.rect[3]!) as number[];
    return {
      box: { left: Math.min(x, right) / view.width, top: Math.min(y, bottom) / view.height, width: Math.abs(right - x) / view.width, height: Math.abs(bottom - y) / view.height },
      url: it.url ?? null, to: it.dest ?? null,
    };
  });
}
