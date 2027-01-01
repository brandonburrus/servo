import { readFile } from "node:fs/promises";
import { defineTool, joinSession } from "servo-agent-plugin-sdk";

// A command in the model's shell. Each property of `input` is a flag.
const countWords = defineTool<{ file: string }>("count-words", {
  about: "Count the words of a file",
  reads: true,
  input: {
    type: "object",
    properties: { file: { type: "string", description: "The path of the file" } },
    required: ["file"],
  },
  async run({ file }) {
    const text = await readFile(file, "utf8");
    return { file, words: text.split(/\s+/).filter(Boolean).length };
  },
});

// What else a plugin can add: https://getservo.dev/reference/harness-plugins/
await joinSession({ about: "Counts words", tools: [countWords] });
