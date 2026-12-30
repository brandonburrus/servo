# Servo docs videos

The videos on [getservo.dev](https://getservo.dev), kept on a branch of their own so that
a checkout of `main` does not hold them. This branch shares no history with `main`,
and nothing here is built or tested.

The docs name one commit of this branch and a checksum for each file, in
[`docs/videos.json`](https://github.com/brandonburrus/servo/blob/main/docs/videos.json).
A docs build downloads the videos from that commit, so a push here changes nothing on
the site until `main` names the new commit.

## Files

There is one folder for each section of the docs, with the name it has in
`docs/content/latest/`:

| Folder | Section |
|---|---|
| `start/` | Getting Started |
| `use/` | Use Servo |
| `customize/` | Customize Servo |

A video has the name of its page, so the one for `start/install.mdx` is `start/install`.

Each video is two files, cut alike because the player changes between them with the
site's theme: `<folder>/<name>-light.mp4` and `<folder>/<name>-dark.mp4`. The posters and captions are on
`main`, in the same folders under `docs/public/videos/`.

## Add or change a video

1. Make both files 4:3, the shape of the player, and small. The first ones are 1600 by
   1200. Git keeps every edition for good, and the docs refuse a file over 2 MB:

   ```sh
   ffmpeg -i in.mp4 -c:v libx264 -preset veryslow -tune animation -crf 28 -g 300 -refs 4 -level 4.1 \
     -pix_fmt yuv420p -c:a aac -b:a 48k -ac 1 -movflags +faststart <name>-light.mp4
   ```

2. Commit them to this branch, in the folder of their section, and push it.
3. On a branch from `main`, put the posters (`<name>-light.webp`, `<name>-dark.webp`) and
   the captions (`<name>.vtt`) in `docs/public/videos/<folder>/`, and show the video on its page:

   ```mdx
   <Video name="start/install" title="Installing Servo" length="0:38" />
   ```

4. In `docs/`, run `npm run videos:pin`. It writes the newest commit of this branch and the
   checksums to `videos.json`. Commit that with the page.

## Rules

- Never rewrite or delete this branch. Every release names a commit of it, and its docs
  can be built again only while that commit is here.
- Do not remove a video that a released page shows. The archived docs still show it.
