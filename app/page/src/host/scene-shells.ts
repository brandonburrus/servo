import type { Heard, Shells } from "../model/terminals";

const PROMPT = "\x1b]133;D\x07\x1b]133;A\x07\x1b[36mservo\x1b[0m \x1b[35mfeat/rate-limit\x1b[0m \x1b[32m❯\x1b[0m ";
const SAYS: Record<string, string> = {
  "git status --short": " \x1b[31mM\x1b[0m src/limit.rs\n \x1b[31mM\x1b[0m src/router.rs\n\x1b[31m??\x1b[0m tests/limit.rs",
  "cargo test limit": [
    "\x1b[1;32m   Compiling\x1b[0m servo-gateway v0.4.0 (/Users/sam/code/servo)", "\x1b[1;32m    Finished\x1b[0m test profile in 3.41s", "",
    "running 3 tests", "test limit::allows_a_burst ... \x1b[32mok\x1b[0m", "test limit::refills_over_time ... \x1b[32mok\x1b[0m",
    "test limit::says_when_to_try_again ... \x1b[31mFAILED\x1b[0m", "",
    "\x1b[1;33mwarning\x1b[0m: see \x1b[34mhttps://example.com/limits\x1b[0m", "test result: \x1b[31mFAILED\x1b[0m. 2 passed; 1 failed",
  ].join("\n"),
};

/** Shells for the scenes, which know two commands and `cargo run`, which goes on until Control-C. */
export const shells: Shells = {
  shell: "zsh",
  open: async (_folder, _columns, _rows, heard: (it: Heard) => void) => {
    let line = "";
    let isRunning = false;
    const shows = (text: string) => heard(new TextEncoder().encode(text.replaceAll("\n", "\r\n")));
    const runs = (command: string) => {
      shows("\n\x1b]133;C\x07");
      if (command === "exit") return heard({ over: true });
      if (command === "cargo run") {
        isRunning = true;
        shows("\x1b[1;32m     Running\x1b[0m target/debug/servo-gateway\nListening on http://localhost:8080\n");
        return heard({ runs: command });
      }
      if (command) shows(`${SAYS[command] ?? `zsh: command not found: ${command.split(" ")[0]}`}\n`);
      shows(PROMPT);
    };
    shows(PROMPT);
    for (const command of Object.keys(SAYS)) {
      shows(command);
      runs(command);
    }
    return {
      write: (text) => {
        for (const key of text) {
          if (key === "\x03") {
            shows("^C\n");
            if (isRunning) heard({ runs: null });
            isRunning = false;
            line = "";
            shows(PROMPT);
          } else if (isRunning) continue;
          else if (key === "\r") {
            const command = line.trim();
            line = "";
            runs(command);
          } else if (key === "\x7f") {
            if (line) shows("\b \b");
            line = line.slice(0, -1);
          } else if (key >= " ") {
            line += key;
            shows(key);
          }
        }
      },
      taken: () => {}, resize: () => {}, close: () => {},
    };
  },
};
