import { describe, expect, test } from "vitest";
import { CHATS } from "../src/model/sidebar";
import { Place } from "../src/model/place";
import { SERVO, World } from "./world";

describe.skipIf(!SERVO)("the prompts from before", { timeout: 30_000 }, () => {
  test("never take the place of what the owner writes", () => World.with([], "all", async (world) => {
    const { desk } = await world.opens();
    desk.prompts.add("old");
    desk.prompts.add("new");
    const place = new Place(desk);
    desk.hasSetUp(CHATS, null);
    const at = place.conversation!;
    at.write("a draft");
    expect([at.recalls(-1), at.draft]).toEqual([true, "new"]);
    // Written over what was recalled, in one step or two, it is a draft of its own.
    for (const steps of [["mine"], ["", "mine"]]) {
      for (const text of steps) at.write(text);
      expect([at.isRecalled, at.recalls(1), at.draft]).toEqual([false, false, "mine"]);
      expect([at.recalls(-1), at.draft, at.recalls(-1), at.draft]).toEqual([true, "new", true, "old"]);
      expect([at.recalls(1), at.recalls(1), at.draft]).toEqual([true, true, "mine"]);
      at.recalls(-1);
    }
    // The draft is what is there after a restart, not the prompt.
    expect([at.isRecalled, desk.draftOf(desk.draftKey(at))]).toEqual([true, "mine"]);
  }));
});
