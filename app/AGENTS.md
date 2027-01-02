# app/

The Mac app: a [Tauri](https://tauri.app) shell around a page ([spec](../spec/tech/mac-app.md),
[ADR-0150](../spec/adr/0150-the-mac-app-is-a-tauri-app.md)). It is not released, and the public docs do not mention it.

- `page/`: TypeScript and React. `src/model` holds what the app knows and never draws, `src/ui` draws it, and `src/host` is
  the only place that reaches outside of the page. `servo web` packs the same page with another `Host`, `web.ts`
  ([spec](../spec/tech/web.md)). What only a browser has begins in `src/web.tsx`. `host.isAway` is true there: hide what needs the Mac that the owner sits at.
- `shell/`: Rust. The windows, the menu bar, and a `servo rpc` process for each window. A Cargo workspace of its own. `src/mac` has all that calls
  macOS, `src/linux` the same for Linux ([spec](../spec/tech/linux-app.md)), and `src/mac/browser` puts Chromium into the window, and `page/src/model/browser` has all that the
  [browser](../spec/tech/browser.md) decides. `terminals/` is a crate of its own that runs the owner's shells and needs no Mac to be tested.

## Constraints

- **Servo is reached only through `servo rpc`.** Its types are in `page/src/servo-protocol.ts`, which `task app:types` writes.
- **Nothing in the app sends telemetry or analytics, and the page loads nothing from the network.** The policy in
  `shell/tauri.conf.json` enforces the second. A picture in a reply is a link.
- **A reply is untrusted text.** `page/src/model/html.ts` lists the HTML tags that are drawn, and only the attributes in
  `Tag` go on. Never set HTML from a string.
  A page or a drawing that a reply shows goes into `page/src/ui/Preview.tsx` and nowhere else, and a formula through `page/src/model/math.ts`, where KaTeX may not link or load. A value that somebody could use goes through `page/src/model/secrets.ts`.
  The SVG of a diagram goes through `page/src/model/drawing.ts`, which lists the elements, attributes, and styles that are drawn.
- **What a terminal shows is untrusted too.** `page/src/ui/screen.ts` is the only file that knows `ghostty-web`. A new version needs a look at the internals
  that it reaches into (`hidesAnchors` and `sharpens`), and a run of `page/e2e/terminal.test.ts`.
- **A command that the page may call is named in `shell/build.rs` and in `shell/capabilities/main.json`, in `linux.json` too when Linux has it, or in `quick.json` for the panel over other apps.**
- **Nothing may flicker or jump.** A row keeps its identity while it changes, what is above the view keeps its place, and
  sending a message does not scroll.
- **The panel over other apps has no `servo rpc`.** It holds the quick window and the menu of the item in the menu bar (`ui/Quick.tsx`, `shell/src/mac/quick.rs`). The main window's page
  knows and does all of it (`model/quick.ts`), so that page has to go on while its window is closed.

- **Each text that stands by itself begins with a capital**: a label, a message, a hint, an error. Servo's own texts often begin small, because the terminal puts them
  into a line, so they go through `sentence` or `told` in `page/src/model/words.ts`, and `Problem` does it by itself. Names stay as they are. `screens*.test.ts` find
  what begins small.
- **What a session calls the owner for has one icon and color everywhere**, from `page/src/ui/CallIcon.tsx`. `shell/notices/` has the same as pictures for
  notifications, in the colors of dark mode, so a change to one is a change to both.
- **A warning or an error has an icon**, `triangle-alert`, and no dot.
- **Every click and key shows something within 40 ms, also when Servo is slow.** What has to be asked for opens at once with its shape from `page/src/ui/Coming.tsx`, or waits for `soonOr` in
  `page/src/model/soon.ts`, and never longer. `page/e2e/feedback.test.ts` holds the page to it: a new page, menu, or command gets a line there. `shell/test/speed.py` measures the real app on a Mac.
- **The settings window is made before it is asked for, and closing it only hides it.** Its page hears `opens`.
- **A spinner says that a session works, and never that something loads.** What loads has its shape from `page/src/ui/Coming.tsx`, `?wait=<call>` keeps a scene waiting for that
  call, and `parts.test.ts` lists the files that may draw a spinner.

## Working on it

- A setting is a row in `page/src/model/pages.ts`. One of the app alone goes into `Look` in `model/look.ts`, which the shell keeps in `look.json` for all windows.
- `npm run dev` in `page/` opens it without Servo, `?settings=<page>` the settings, and `?quick=quick` or `?quick=menu` the panel over other apps. `?scene=<name>` picks one of `src/host/scene-data.ts`, such as `gfm`.
- `&linux` after a scene shows the window of Linux, and `&linux=close,minimize:` one whose desktop has those buttons on the left. `task linux:test` checks the shell on Linux and uses the real
  app on a screen that nobody sees (`shell/test/linux.py`), not as root.
- `task mac:test` runs every check. `task mac:build` puts `Servo.app` under `shell/target/release/bundle/macos/`.
- `task mac:e2e` uses the built page in WebKit on Linux with real clicks and keys, against a real `servo rpc` (`page/e2e/`). A failed test leaves a picture in
  `page/e2e/failed/`. A bug that the owner found gets a test there. `screens*.test.ts` measure whether icons and words in a line are level, whether buttons side by
  side have one shape, and whether each button can be clicked: a new screen, menu or dialog gets a line in one of them.
- To try a build without your own sessions, start the program inside `Servo.app` with another `HOME`. `open` starts it in yours.
