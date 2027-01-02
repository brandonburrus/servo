import { expect, test } from "vitest";
import { Updates } from "../src/model/updates";

const made = (found: string | null, installs: () => Promise<boolean>) => {
  const updates = new Updates({ found: async () => found, install: installs });
  updates.begin();
  return updates;
};
const settle = () => new Promise((done) => setTimeout(done));

test("a newer version is offered, installed, and then needs a start", async () => {
  const updates = made("1.2.0", async () => true);
  await settle();
  expect(updates.state).toEqual({ is: "found", version: "1.2.0" });
  const installs = updates.install();
  expect(updates.state?.is).toBe("installing");
  await installs;
  expect(updates.state?.is).toBe("installed");
});

test("without the password it is offered again, and a failure says why", async () => {
  const closed = made("1.2.0", async () => false);
  await settle();
  await closed.install();
  expect(closed.state?.is).toBe("found");
  const fails = made("1.2.0", () => Promise.reject("apt is busy"));
  await settle();
  await fails.install();
  expect(fails.state).toEqual({ is: "failed", version: "1.2.0", why: "apt is busy" });
});

test("there is nothing without a newer version, and for an app that cannot update itself", async () => {
  const updates = made(null, async () => true);
  await settle();
  expect(updates.state).toBe(null);
  const other = new Updates(undefined);
  other.begin();
  await settle();
  expect(other.state).toBe(null);
});
