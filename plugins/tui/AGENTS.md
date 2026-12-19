# AGENTS.md

`servo-agent-tui` is the terminal frontend, linked as a plugin (frontend id
`tui`). User-facing behavior is documented under
`docs/content/latest/reference/` (`keybinds.mdx`, `slash-commands.mdx`,
`built-in-plugins/tui.mdx`); the visual system is `spec/DESIGN.md`; the surface
contract is `spec/tech/surfaces.md`.

## How it fits

- `frontend.rs` runs the loop (session events, keys, a tick) and `surface.rs` holds
  what a slash command shares with it behind locks. `app.rs` is the state and the
  key handling, `view.rs` draws one frame from `View::from(&App)`.
- **Keys are data.** Every key the surface answers is a row of `DEFS` in
  `keymap.rs`: the action, the place that takes it (`Context`), its `keybinds.json`
  id, its default keys, and whether a person may move it (`fixed`). `App::route`,
  `perform`, and `answer`, the picker and startup loops in `surface.rs`, the
  status-row hints (`view.rs` `control_hints`), and the picker's top edge
  (`picker.rs` `keys_line`) all read the one `Keymap`, so a moved key is taught
  and answered everywhere. `keymap_file.rs` reads `keybinds.json` once, in
  `Interactive::run`, and its problems are startup warnings, never a refusal to
  open.
- To add a key: add a row to `DEFS`, handle its `KeyAction` where its context has
  the keyboard, and add it to the action table in `reference/keybinds.mdx`.
  `every_default_key_parses...` and `the_defaults_hold_no_conflict` keep the table
  honest.

## Gotchas

- **Resolution is per place, not global.** Prompt and transcript are one conflict
  set (`Keymap::focus`); completion, picker, and approval each stand alone. The
  completion list and the approval box look keys up exactly (`Esc`, and `Tab` for
  the list, survive a held modifier) so `Shift+Up` still scrolls under an open
  list; the focus set retries the nearest weaker form of a key (`Alt+Shift+Up` is
  `Shift+Up`, `Ctrl+Alt+C` is `Ctrl+C`) but never turns Enter or a Ctrl character
  into a plainer key; a picker retries every key down to the bare one. Modifiers a
  binding cannot name (Super, Hyper, Meta) stay part of the key, so `Super+Enter`
  is never `Enter`.
- **Fixed and reserved keys cannot be moved**: `Esc`, `Ctrl+C`, and the keys of a
  `fixed` action in the same set (`usable` in `keymap_file.rs`). Plain characters
  are bindable only in the picker, because everywhere else a letter is text.
  Loosening either risks a surface with no key that interrupts a turn or denies
  an escalation.
- **Run this crate's tests with `cargo nextest`, not `cargo test`.** One test
  changes the process's working directory
  (`a_working_directory_that_is_gone_makes_no_fork`); in a shared process it
  breaks every test that reads the directory afterwards. Nextest runs each test in
  its own process.
- `View` is a pure function of `App`: hints and the picker edge take the keymap
  through `View.keys`, so a snapshot depends on keys the test gives it
  (`Keymap::standard()` in tests).
