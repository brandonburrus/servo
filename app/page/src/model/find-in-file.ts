import { finderOf } from "./said";
import { Store } from "./store";

/** The search in the text that the side panel shows. What shows it says where the text is. */
export class FindInFile extends Store {
  isOpen = false;
  /** Changes when the field should get the keyboard. */
  calls = 0;
  text = "";
  pattern: RegExp | null = null;
  count = 0;
  /** Which one is shown, from 0. */
  now = 0;
  /** Changes when another one should come into view. */
  goes = 0;

  /** Open it, or give it the keyboard again. `text` is what was selected. */
  open(text = "") {
    this.calls += 1;
    this.isOpen = true;
    if (text) this.look(text);
    else this.changed();
  }
  close() {
    if (!this.isOpen) return;
    this.isOpen = false;
    this.count = this.now = 0;
    this.changed();
  }
  look(text: string) {
    this.text = text;
    this.pattern = finderOf(text);
    if (!this.pattern) this.count = this.now = 0;
    this.goes += 1;
    this.changed();
  }
  /** Go to the next one, or with -1 to the one before. */
  go(by: 1 | -1) {
    if (!this.count) return;
    this.now = (this.now + by + this.count) % this.count;
    this.goes += 1;
    this.changed();
  }
  /** How many there are in what is shown, and which of them that is. */
  tells(count: number, now: number) {
    if (count === this.count && now === this.now) return;
    this.count = count;
    this.now = now;
    this.changed();
  }
}
