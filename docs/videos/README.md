# Video notes

Each docs video has a note here, in the folder and with the name of its page. A note says
what the video shows, so that you can tell whether a change makes it wrong without playing
it. The spoken text is in the captions, which the note links to.

## Ask the owner first

Never replace, remake, shorten, retitle, or remove a video on your own, and don't move the
pin in `videos.json`. This also holds for a small fix such as a new title card.

1. When a change makes a video wrong, tell the owner which video and which scene, and say
   what you suggest. Finish the rest of the change without waiting.
2. After the owner's yes, make the new video in both themes and send it to them.
3. After they approve that video, push it to the `doc-videos` branch and run
   `npm run videos:pin`. Update its captions, posters, length on the page, and note in the
   same pull request.

## Find the videos that a change touches

Search the notes and the captions for the command, key, setting, or label that changes:

```sh
grep -rl -e '/compact' docs/videos docs/public/videos --include='*.md' --include='*.vtt'
```

Almost every video also shows the main view of the terminal: the first and last line, the
prompt, and folded steps. The notes don't repeat that. A new look there touches all of
them.

## How the videos were made

- 4:3 at 1600 by 1200 pixels, one dark and one light file, each below 2 MB. The terminal
  in each has Servo's own theme of that kind.
- The terminal screens are recordings of Servo with scripted answers in place of a model.
  Web pages, such as GitHub's, are drawn.
- The scripts and recordings behind them are not in this repository. Ask the owner for
  them.
- The README of the
  [`doc-videos`](https://github.com/brandonburrus/servo/tree/doc-videos) branch says how to
  add a file.

A test in `docs/scripts/videos.test.mjs` fails when a video has no note, or a note has no
video.
