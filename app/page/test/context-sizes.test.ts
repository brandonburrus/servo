import { expect, test } from "vitest";
import { shareOf, tokensFine } from "../src/model/usage";

test("sizes under each other have a tenth, and something is never nothing", () => {
  expect([374, 1000, 1100, 138_340, 999_949, 999_950, 1_000_000].map(tokensFine)).toEqual(["374", "1k", "1.1k", "138.3k", "999.9k", "1M", "1M"]);
  expect([shareOf(138_300, 1e6), shareOf(600, 1e6), shareOf(374, 1e6), shareOf(0, 1e6)]).toEqual(["13.8%", "0.1%", "<0.1%", "0.0%"]);
});
