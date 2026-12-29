/** A title that is too long fades out, and slides by while the pointer is on it. */
const GAP = 36;
const SPEED = 45;
const WAIT = 600;

const partsOf = (title: HTMLElement) => {
  const run = title.firstElementChild as HTMLElement;
  return { run, name: run.firstElementChild as HTMLElement };
};

export const measure = (title: HTMLElement) =>
  title.toggleAttribute("data-long", partsOf(title).name.offsetWidth > title.clientWidth - 10 + 0.5);

export function slide(title: HTMLElement | null | undefined) {
  if (!title?.hasAttribute("data-long")) return;
  if (matchMedia("(prefers-reduced-motion:reduce)").matches) return;
  const { run, name } = partsOf(title);
  const way = name.offsetWidth + GAP;
  const all = (way / SPEED) * 1000 + WAIT;
  title.setAttribute("data-go", "");
  for (const it of run.getAnimations()) it.cancel();
  run.animate(
    [{ transform: "none" }, { transform: "none", offset: WAIT / all }, { transform: `translateX(${-way}px)` }],
    { duration: all, iterations: Infinity },
  );
}

export function unslide(title: HTMLElement | null | undefined) {
  if (!title?.hasAttribute("data-go")) return;
  const { run } = partsOf(title);
  const from = getComputedStyle(run).transform;
  for (const it of run.getAnimations()) it.cancel();
  run.animate([{ transform: from }, { transform: "none" }], { duration: 200, easing: "ease-out" })
    .onfinish = () => title.removeAttribute("data-go");
}
