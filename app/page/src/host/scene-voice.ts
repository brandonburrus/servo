import type * as Servo from "servo-protocol";

const FILES: Servo.VoiceFile[] = [
  { name: "parakeet-unified-en-0.6b", bytes: 700e6, license: "NVIDIA Open Model License", page: "https://huggingface.co/nvidia/parakeet-unified-en-0.6b", url: "https://huggingface.co/model" },
  { name: "NeMo-Speech.cpp 0.4.0", bytes: 8.6e6, license: "Apache-2.0", page: "https://github.com/NVIDIA/NeMo-Speech.cpp", url: "https://github.com/program" },
];

/** `?voice=` says how voice input stands: `new` before the download, `hold`, or `off`. What is heard, a test says with `voice`. */
export function voice(at: URLSearchParams, say: (method: string, params: unknown) => void) {
  const how = at.get("voice");
  let isThere = how !== "new";
  Object.assign(window, { voice: (method: string, params: unknown) => say(`voice.${method}`, params) });
  return (method: string): object | null | undefined => {
    switch (method) {
      case "voice.status":
        return how === "off" ? { state: "off" } : !isThere ? { state: "not_installed", files: FILES } : { state: "ready", ...(how === "hold" ? { holds: true } : {}) } satisfies Servo.VoiceState;
      case "voice.install":
        isThere = true;
        say("voice.progress", { bytes: 0, total: 708.6e6 } satisfies Servo.VoiceProgress);
        // It goes on as the test says.
        return at.has("quick-voice") ? {} : undefined;
      case "voice.start": case "voice.stop": return {};
      case "voice.cancel":
        queueMicrotask(() => say("voice.ended", {}));
        return {};
      default: return null;
    }
  };
}
