// Tracing the contours costs a phone 70 to 180 ms, so it and the fade stay off the main thread.
import { createTopography, type TopographyPaths } from './topography';
import { coverOpacity, createFadeNoise, FADE_HEIGHT, FADE_MS, FADE_WIDTH } from './topography-fade';

export interface TopographyRequest {
  id: number;
  /** The cover to dissolve. Absent when motion is reduced or the browser cannot hand one over. */
  cover?: { canvas: OffscreenCanvas; color: string };
}

/** The paths come first, then a reply without them once the cover is gone. */
export interface TopographyReply {
  id: number;
  paths?: TopographyPaths;
}

let latest = 0;
const reply = (message: TopographyReply) => postMessage(message);

addEventListener('message', ({ data: { id, cover } }: MessageEvent<TopographyRequest>) => {
  latest = id;
  const paths = createTopography();
  const context = cover?.canvas.getContext('2d');
  if (!cover || !context) {
    reply({ id, paths });
    reply({ id });
    return;
  }

  const noise = createFadeNoise();
  const image = new ImageData(FADE_WIDTH, FADE_HEIGHT);
  const draw = (progress: number) => {
    for (let index = 0; index < noise.length; index += 1) {
      image.data[index * 4 + 3] = coverOpacity(noise[index], progress) * 255;
    }
    context.putImageData(image, 0, 0);
    context.globalCompositeOperation = 'source-in';
    context.fillStyle = cover.color;
    context.fillRect(0, 0, FADE_WIDTH, FADE_HEIGHT);
  };

  let start = 0;
  const step = (now: number) => {
    if (id !== latest) return;
    start ||= now;
    const progress = Math.min(1, (now - start) / FADE_MS);
    draw(progress);
    if (progress < 1) requestAnimationFrame(step);
    else reply({ id });
  };
  draw(0);
  // A frame reaches the page after this callback, so send the contours once the cover hides them.
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      reply({ id, paths });
      requestAnimationFrame(step);
    }),
  );
});
