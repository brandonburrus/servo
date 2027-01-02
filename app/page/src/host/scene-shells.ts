import type { Heard, Shells } from "../model/terminals";

const prompt = (code = 0) => `\x1b]133;D;${code}\x07\x1b]133;A\x07\x1b[36mservo\x1b[0m \x1b[35mfeat/rate-limit\x1b[0m \x1b[32m❯\x1b[0m `;
const SAYS: Record<string, string> = {
  "git status --short": " \x1b[31mM\x1b[0m src/limit.rs\n \x1b[31mM\x1b[0m src/router.rs\n\x1b[31m??\x1b[0m tests/limit.rs",
  "cargo test limit": [
    "\x1b[1;32m   Compiling\x1b[0m servo-gateway v0.4.0 (/Users/sam/code/servo)", "\x1b[1;32m    Finished\x1b[0m test profile in 3.41s", "",
    "running 3 tests", "test limit::allows_a_burst ... \x1b[32mok\x1b[0m", "test limit::refills_over_time ... \x1b[32mok\x1b[0m",
    "test limit::says_when_to_try_again ... \x1b[31mFAILED\x1b[0m", "",
    "\x1b[1;33mwarning\x1b[0m: see \x1b[34mhttps://example.com/limits\x1b[0m", "test result: \x1b[31mFAILED\x1b[0m. 2 passed; 1 failed",
  ].join("\n"),
};

/** What the scripts of the scenes print at once and after a moment, and how they end, if they do. */
const SCRIPTS: Record<string, [first: string, then: string, code?: number]> = {
  "npm run dev": [
    "\n> docs@1.4.0 dev\n> astro dev\n\n",
    "\x1b[42;30m astro \x1b[0m \x1b[32mv7.2.0\x1b[0m ready in 612 ms\n\n┃ Local    \x1b[36mhttp://localhost:4321/\x1b[0m\n┃ Network  use --host to expose\n\nwatching for file changes...\n",
  ],
  "task test:load": [
    "task: [test:load] k6 run load/keys.js\n",
    "\n  p50............: 41 ms\n  p99............: \x1b[31m812 ms\x1b[0m\n\n\x1b[31mtest result: FAILED\x1b[0m. p99 was 812 ms, and 250 ms is allowed\n", 1,
  ],
};
const TAKES = 600;

/** Shells for the scenes, which know two commands, the scripts, and `cargo run`, which goes on until Control-C. */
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
      if (command in SCRIPTS || /^(task|npm|make|dropdb) /.test(command)) {
        const [first, then, code] = SCRIPTS[command] ?? ["", "\x1b[32mDone\x1b[0m\n", 0];
        isRunning = true;
        shows(first);
        heard({ runs: command.split(" ")[0]! });
        return void setTimeout(() => {
          if (!isRunning) return;
          shows(then);
          if (code === undefined) return;
          isRunning = false;
          heard({ runs: null });
          shows(prompt(code));
        }, TAKES);
      }
      if (command) shows(`${SAYS[command] ?? `zsh: command not found: ${command.split(" ")[0]}`}\n`);
      shows(prompt());
    };
    shows(prompt());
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
            shows(prompt(130));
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
