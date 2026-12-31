import { expect, test } from "vitest";
import { Growing } from "../src/model/growing";
import { parse } from "../src/model/rich";

const TEXT = `# Title

Some **bold** words, a [link](https://a.example/b) and \`code\`.
They go on here.

- one
- two

  more of two

  \`\`\`ts
  const a = 1;
  \`\`\`

1. first

2. second
   - inner
3. third

> a quote
goes on

| a | b |
|---|---|
| 1 | 2 |

\`\`\`rust
fn main() {

    let x: Vec<u8> = 1;
}
\`\`\`

    indented code

    goes on

Setext
======

***

* star

* another

- dash
+ plus
~~gone~~ and *more* at the end
`;

/** The tree without what is not there, which the two ways of reading say differently. */
const plain = (it: unknown) => JSON.parse(JSON.stringify(it));
const grows = (text: string, step: number) => {
  const growing = new Growing();
  for (let at = step; at < text.length + step; at += step) {
    const now = text.slice(0, at);
    expect(plain(growing.read(now).children), JSON.stringify(now.slice(-30))).toEqual(plain(parse(now).children));
  }
};

test("text that grows is read as if it had come at once", () => {
  grows(TEXT, 1);
  grows(TEXT, 7);
  grows(TEXT.repeat(3), 23);
});

test("what comes later still changes what was said before it", () => {
  grows("See [this] and that[^1].\n\nA part.\n\nAnother.\n\n[this]: https://a.example\n\n[^1]: A note.\n\nMore.\n\nAnd more.\n", 1);
  grows("One.\n\nTwo.\n\n<details><summary>Open</summary>\n\nInside.\n\nAlso.\n\n</details>\n\nAfter.\n\nLast.\n", 1);
});

test("a long text costs only its end", () => {
  const growing = new Growing();
  // `Vec<u8>` in code is no tag.
  let text = TEXT.repeat(20);
  growing.read(text);
  text += "\n\nOne.\n\nTwo.\n\nThree.";
  const before = growing.read(text).children;
  const after = growing.read(`${text} More`).children;
  expect(after.length).toBe(before.length);
  expect(before.slice(0, -2).every((it, at) => it === after[at])).toBe(true);
});

test("another text is read anew", () => {
  const growing = new Growing();
  growing.read("One.\n\nTwo.\n\nThree.");
  expect(plain(growing.read("Other.").children)).toEqual(plain(parse("Other.").children));
});
