import { expect, test } from "vitest";
import { addressOf, shortAddress } from "../src/model/address";

test("gives an address the scheme it needs", () => {
  expect(["localhost:5173", "127.0.0.1/a", "example.com/b?c", "http://a.test", "server:8080"].map(addressOf)).toEqual([
    "http://localhost:5173/", "http://127.0.0.1/a", "https://example.com/b?c", "http://a.test/", "https://server:8080/",
  ]);
});
test("refuses what is no page of the web", () => {
  expect(["", "two words", "word", "file:///etc/passwd", "javascript:alert(1)", "chrome://version", "data:text/html,a", "http://"].map(addressOf))
    .toEqual(Array(8).fill(null));
});
test("shows an address shortly", () => {
  expect(["http://localhost:5173/", "https://a.test/b/", "about:blank"].map(shortAddress)).toEqual(["localhost:5173", "a.test/b/", ""]);
});
