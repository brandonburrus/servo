/**
 * Moves the lights on the border of a prompt the way the terminal does: still in an empty
 * field, drifting while a line waits, and quick with a trail while a turn runs. The numbers
 * are those of `plugins/tui/src/lights.rs`.
 */

export type Doing = 'idle' | 'types' | 'waits' | 'works';

/** Percent of the way round each second, how bright, and how much of a trail. */
const AIMS: Record<Doing, { speed: number; bright: number; trail: number }> = {
  idle: { speed: 0, bright: 0.42, trail: 0 },
  waits: { speed: 3, bright: 0.72, trail: 0 },
  types: { speed: 5.5, bright: 0.72, trail: 0 },
  works: { speed: 24, bright: 1, trail: 1 },
};
const PULL = 2.6;

const eased = (from: number, to: number, passed: number, takes: number) =>
  from + (to - from) * (1 - Math.exp(-passed / takes));

/** A part of the way between the two lights, as the nearest one to the middle of an edge. */
const nearest = (part: number) => part - Math.round(part);

export function moveLights(el: HTMLElement): { set(doing: Doing): void; stop(): void } {
  let doing: Doing = 'idle';
  let { speed, bright, trail } = AIMS.idle;
  let at = 0;
  let goal: number | null = null;
  let last: number | null = null;
  let frame = 0;
  let seen = true;

  const paint = () => {
    // The lights are half of the way round apart, so the way between them is the unit.
    const part = at / 50;
    const strength = Math.min(1, (bright * 0.62 + 0.38) * 1.15);
    el.style.setProperty('--lights-at', nearest(part).toFixed(4));
    el.style.setProperty('--lights-side-at', nearest(part - 0.5).toFixed(4));
    el.style.setProperty('--lights-rest', (strength * (1 - trail)).toFixed(3));
    el.style.setProperty('--lights-work', (strength * trail).toFixed(3));
    el.style.setProperty('--lights-trail', trail.toFixed(3));
  };

  const step = (now: number) => {
    frame = 0;
    const passed = last === null ? 0 : Math.min((now - last) / 1000, 0.2);
    last = now;
    const aims = AIMS[doing];
    bright = eased(bright, aims.bright, passed, aims.bright > bright ? 0.3 : 0.7);
    trail = eased(trail, aims.trail, passed, aims.trail > trail ? 0.7 : 0.5);
    if (doing === 'idle') {
      // Slow down to stand at the next top and bottom, without going past them.
      goal ??= Math.ceil((at + speed / PULL - 0.01) / 50) * 50;
      for (let part = 0; part < 4; part += 1) {
        speed += (PULL * PULL * (goal - at) - 2 * PULL * speed) * (passed / 4);
        at += speed * (passed / 4);
      }
      if (Math.abs(goal - at) < 0.02 && Math.abs(speed) < 0.05) [at, speed, goal] = [0, 0, null];
    } else {
      goal = null;
      speed = eased(speed, aims.speed, passed, aims.speed > speed ? 0.45 : 0.9);
      at = (at + speed * passed) % 100;
    }
    paint();
    const settled =
      doing === 'idle' &&
      speed === 0 &&
      Math.abs(bright - aims.bright) < 0.004 &&
      trail < 0.004;
    if (settled) last = null;
    else go();
  };

  const go = () => {
    if (!frame && seen) frame = window.requestAnimationFrame(step);
  };

  const halt = () => {
    window.cancelAnimationFrame(frame);
    frame = 0;
    last = null;
  };

  const watcher = new IntersectionObserver(([entry]) => {
    seen = entry?.isIntersecting ?? true;
    if (seen) go();
    else halt();
  });
  watcher.observe(el);
  el.dataset.moving = 'true';
  paint();

  return {
    set(next) {
      if (next === doing) return;
      doing = next;
      go();
    },
    stop() {
      halt();
      watcher.disconnect();
      delete el.dataset.moving;
      el.removeAttribute('style');
    },
  };
}
