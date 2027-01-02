import { Store } from "./store";

type Katex = typeof import("katex").default;

/** What draws formulas. It comes with the first one, and no reply waits for it. */
class Maths extends Store {
  private library: Katex | null = null;
  private isComing = false;

  get isReady() {
    return this.library !== null;
  }
  comes = () => {
    if (this.isComing) return;
    this.isComing = true;
    void Promise.all([import("katex"), import("katex/dist/katex.min.css")]).then(
      async ([{ default: it }]) => {
        // With other letters, a formula would have another size for a moment.
        const fonts = ["KaTeX_Main", "italic 1em KaTeX_Math", "KaTeX_Size1", "KaTeX_Size2", "KaTeX_AMS"].map((name) => document.fonts.load(name.includes(" ") ? name : `1em ${name}`));
        await Promise.race([Promise.allSettled(fonts), new Promise((done) => setTimeout(done, 300))]);
        this.library = it;
        this.changed();
      },
      () => (this.isComing = false),
    );
  };

  /** Draw `code` into `element`, or say that it can't be read. Nothing in it loads, links, or names a part of the page. */
  draw(code: string, element: HTMLElement, isBlock: boolean): boolean {
    try {
      this.library!.render(code, element, { displayMode: isBlock, output: "html", throwOnError: true, strict: false, trust: false, maxExpand: 500, maxSize: 20 });
      return true;
    } catch {
      element.replaceChildren();
      return false;
    }
  }
}
export const maths = new Maths();
