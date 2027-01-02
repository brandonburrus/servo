// What the examples of the guide for TypeScript get as `servo-agent-sdk` in the tests: the package
// with an `Agent` that reaches the scripted model, whichever model an example names.

import * as sdk from "../../../../sdk/typescript/src/index.ts";

export * from "../../../../sdk/typescript/src/index.ts";

const { SERVO, MODEL } = process.env;

export class Agent extends sdk.Agent {
  constructor(options: sdk.AgentOptions) {
    // One below another has no model of its own in the guide, and nothing else of this.
    const isBelow = options.model === undefined;
    const ours: Partial<sdk.AgentOptions> = {
      model: "mock/scenario",
      servo: SERVO,
      apiKey: "key-of-the-shop",
      settings: {
        "providers.mock.base_url": MODEL,
        "providers.mock.capabilities.request_params": ["response_format"],
      },
      // The tests run on any system this way.
      shell: sdk.Shell.scratch({ unsandboxed: true }),
    };
    super(isBelow ? options : { ...options, ...ours });
  }
}

/** The agent that the examples go on with. */
export const shop = () => new Agent({ name: "support", model: "openai/gpt-6.2-sol" });
