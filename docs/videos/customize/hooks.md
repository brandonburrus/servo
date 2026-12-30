# Hooks

Title card: "Hooks", "Your own checks, every time".

- Page: [`customize/hooks.mdx`](../../content/latest/customize/hooks.mdx)
- Narration: [`hooks.vtt`](../../public/videos/customize/hooks.vtt)

## What it shows

Look at the video again when one of these changes:

- `~/bin/check-tests.sh`, a small script
- The `hooks` settings: `handlers`, `event`, `type`, and `command`, with the `pre_turn_end` event
- A stop that the hook refuses, and the turn that follows
- Says: deny rules always win, and a person's own hooks run outside the sandbox

## Scenes

| Time | Heading | Line below |
|---|---|---|
| 0:05 | When something happens | Servo runs your own program. |
| 0:13 | Write a small script | This one checks that the tests have run. |
| 0:18 | Add it to your settings | With the event it's for. |
| 0:21 | Not so fast | The hook says no, and tells the model why. |
| 0:26 | Now it's done | The tests ran, and they pass. |
| 0:30 | What a hook can't do | Your deny rules always win. |
| 0:36 | Keep it small | Your own hooks run outside the sandbox. |
