import { basename } from "node:path";
import { BaseSequencer, type TestSpecification } from "vitest/node";

/**
 * Runs the test files called `names` first, in this order. Vitest starts with the largest, and a long one that
 * starts last keeps the whole run waiting for it.
 */
export const longestFirst = (...names: string[]) =>
  class extends BaseSequencer {
    override async sort(files: TestSpecification[]) {
      const place = (it: TestSpecification) => {
        const at = names.indexOf(basename(it.moduleId, ".test.ts"));
        return at < 0 ? names.length : at;
      };
      return (await super.sort(files)).sort((a, b) => place(a) - place(b));
    }
  };
