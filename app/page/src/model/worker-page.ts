/**
 * What PlantUML takes from a page to write its pictures, for a worker, which has no page: elements that only keep what they are told. It reads
 * nothing of the text as markup, and what comes out goes through `drawing.ts` like every other picture.
 */
const spelled = (text: string) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
let measure: OffscreenCanvasRenderingContext2D | null = null;

class Piece {
  readonly style = {};
  parentNode: Piece | null = null;
  childNodes: Piece[] = [];
  private readonly told = new Map<string, string>();
  constructor(readonly nodeName: string, private readonly text = "") {}
  get tagName() { return this.nodeName; }
  get ownerDocument() { return page; }
  get firstChild(): Piece | null { return this.childNodes[0] ?? null; }
  get lastChild(): Piece | null { return this.childNodes.at(-1) ?? null; }
  get nextSibling(): Piece | null {
    const all = this.parentNode?.childNodes ?? [];
    return all[all.indexOf(this) + 1] ?? null;
  }
  get textContent(): string { return this.text || this.childNodes.map((it) => it.textContent).join(""); }
  set textContent(text: string) {
    this.childNodes = [];
    if (text) this.appendChild(new Piece("#text", String(text)));
  }
  getAttribute(name: string) { return this.told.get(name) ?? null; }
  setAttribute(name: string, value: unknown) { this.told.set(name, String(value)); }
  setAttributeNS(_: unknown, name: string, value: unknown) { this.setAttribute(name, value); }
  removeAttribute(name: string) { this.told.delete(name); }
  appendChild(it: Piece) { return this.insertBefore(it, null); }
  insertBefore(it: Piece, next: Piece | null) {
    it.parentNode?.removeChild(it);
    it.parentNode = this;
    const at = next ? this.childNodes.indexOf(next) : -1;
    this.childNodes.splice(at < 0 ? this.childNodes.length : at, 0, it);
    return it;
  }
  removeChild(it: Piece) {
    this.childNodes = this.childNodes.filter((one) => one !== it);
    it.parentNode = null;
    return it;
  }
  getBBox() {
    measure ??= new OffscreenCanvas(1, 1).getContext("2d")!;
    measure.font = `${this.getAttribute("font-size")}px ${this.getAttribute("font-family")}`;
    const { width, fontBoundingBoxAscent: up, fontBoundingBoxDescent: down } = measure.measureText(this.textContent);
    return { x: 0, y: -up, width, height: up + down };
  }
  toString(): string {
    if (this.nodeName === "#text") return spelled(this.text);
    if (!/^[A-Za-z][\w:-]*$/.test(this.nodeName)) return "";
    return `<${this.nodeName}${[...this.told].map(([name, value]) => ` ${name}="${spelled(value)}"`).join("")}>${this.childNodes.join("")}</${this.nodeName}>`;
  }
}

const page = {
  createElementNS: (_: unknown, name: string) => new Piece(name), createElement: (name: string) => (name === "canvas" ? new OffscreenCanvas(1, 1) : new Piece(name)), createTextNode: (text: string) => new Piece("#text", text),
  createCDATASection: (text: string) => new Piece("#text", text), createComment: () => new Piece("#comment"), createProcessingInstruction: () => new Piece("#told"), importNode: (it: Piece) => it, getElementById: () => null,
  body: new Piece("body"), head: new Piece("head"),
};
Object.assign(globalThis, {
  window: globalThis, document: page, XMLSerializer: class { serializeToString = String; },
  // Only a picture within a picture is read as markup. Those are left out.
  DOMParser: class { parseFromString = () => ({ documentElement: null }); },
});
export {};
