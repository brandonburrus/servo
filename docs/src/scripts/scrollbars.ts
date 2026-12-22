const SCROLLING_CLASS = 'is-scrolling';
const HIDE_AFTER_MS = 900;
const timers = new WeakMap<Element, ReturnType<typeof setTimeout>>();

function markScrolling(el: Element) {
  el.classList.add(SCROLLING_CLASS);
  const pending = timers.get(el);
  if (pending) clearTimeout(pending);
  timers.set(
    el,
    setTimeout(() => {
      el.classList.remove(SCROLLING_CLASS);
      timers.delete(el);
    }, HIDE_AFTER_MS),
  );
}

document.addEventListener(
  'scroll',
  (event) => {
    const target = event.target;
    if (target === document) {
      markScrolling(document.documentElement);
    } else if (target instanceof Element) {
      markScrolling(target);
    }
  },
  { capture: true, passive: true },
);
