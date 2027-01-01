import type { Paragraph, PhrasingContent } from "mdast";
import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { apart, joined, pullOf, reviewOf, spansOf, standingOf } from "../src/model/pull-links";
import { parse, plain, settled } from "../src/model/rich";

const URL = "https://github.com/acme/api/pull/";
const spans = (text: string) => (parse(text).children[0] as Paragraph).children;
/** Links in brackets, and words as they are. */
const said = (all: PhrasingContent[]) => all.map((it) => { const link = pullOf(it); return link ? `[${link.repository}#${link.number}]` : plain(it); }).join("");

describe("links to pull requests", () => {
  test("only the address of a pull request, or its number, is one", () => {
    const isOne = (text: string) => spans(text).some((it) => pullOf(it) !== null);
    for (const text of [`${URL}12`, `See ${URL}12.`, `[#12](${URL}12)`, `[acme/api#12](${URL}12)`, `<${URL}12>`]) expect(isOne(text), text).toBe(true);
    for (const text of [`[this one](${URL}12)`, `[#13](${URL}12)`, `${URL}12/files`, `${URL}12#issuecomment-1`, "https://github.com/acme/api/issues/12", "https://example.com/acme/api/pull/12", "https://github.com.example.com/acme/api/pull/12"])
      expect(isOne(text), text).toBe(false);
  });

  test("what the owner wrote has them too, without the sign after them", () => {
    expect(said(spansOf(`Does ${URL}12, or ${URL}13?`))).toBe("Does [acme/api#12], or [acme/api#13]?");
    expect(said(spansOf(`Is ${URL}12. **right**`))).toBe("Is [acme/api#12]. **right**");
    expect(said(spansOf(`At ${URL}123/files`))).toBe(`At ${URL}123/files`);
  });

  test("a number right before its link is not said twice", () => {
    const of = (text: string) => said(joined(spans(text)));
    expect(of(`Opened #12: ${URL}12`)).toBe("Opened [acme/api#12]");
    expect(of(`Opened #12 (${URL}12).`)).toBe("Opened [acme/api#12].");
    expect(of(`#12 ${URL}12 is next`)).toBe("[acme/api#12] is next");
    expect(of(`Opened #11: ${URL}12`)).toBe("Opened #11: [acme/api#12]");
    expect(of(`Opened #12 (see ${URL}12)`)).toBe("Opened #12 (see [acme/api#12])");
  });

  test("one with a line for itself stands apart, together with those after it", () => {
    const of = (text: string) => apart(spans(text))?.map((it) => (it.links.length ? it.links.map((one) => one.number) : said(it.words)));
    expect(of(`Yours is up:\n${URL}12\n#13: ${URL}13\nBoth wait`)).toEqual(["Yours is up:", [12, 13], "Both wait"]);
    expect(of(`${URL}12`)).toEqual([[12]]);
    expect(of(`One\ntwo, as in ${URL}12`)).toBeUndefined();
    expect(of("No link")).toBeUndefined();
  });

  test("an address that is still written does not show yet", () => {
    expect(settled(`Opened ${URL}1`)).toBe("Opened ");
    expect(settled(`Opened ${URL}12 `)).toBe(`Opened ${URL}12 `);
    expect(settled("See https://example.com/a")).toBe("See https://example.com/a");
  });

  test("a row says what matters most about the checks", () => {
    const of = (state: Servo.PullState, failed: number, running: number, passed: number) => standingOf({ state, checks: { failed, running, passed } });
    expect(of("draft", 1, 1, 4)).toEqual({ text: "1 failed", isBad: true });
    expect(of("open", 0, 2, 3).text).toBe("3 of 5 checks");
    expect(of("open", 0, 0, 3).text).toBe("Passed");
    expect(of("open", 0, 0, 0).text).toBe("");
    expect(of("merged", 1, 0, 3)).toEqual({ text: "Merged", isBad: false });
  });

  test("a card says what the reviewers did", () => {
    const review = (author: string, state: Servo.ReviewState) => ({ author, state, text: { text: "" } });
    const of = (reviews: object[], asked: string[] = [], more: object = {}) => reviewOf({ reviews, asked, summary: { author: "sam", state: "open", ...more } } as unknown as Servo.Pull, "octocat");
    expect(of([review("lin", "approved"), review("mara", "changes_requested")])).toBe("mara asked for changes");
    expect(of([review("lin", "approved")])).toBe("lin approved");
    expect(of([], ["octocat"], { asks_me: true })).toBe("Waits for your review");
    expect(of([], ["lin"])).toBe("Waits for lin");
    expect(of([], ["lin"], { state: "merged" })).toBeNull();
    expect(of([])).toBeNull();
  });
});
