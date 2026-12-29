// Two lights on the rim of the message field, half a turn apart. One speed and one brightness ease between the states, so nothing jumps.
// mode() says 'idle', 'typing', 'rest' (text is waiting, so they drift) or 'working'. It runs only while something changes.
const TWINS = { typing: { v: 5.5, l: .72, r: 0 }, rest: { v: 3, l: .72, r: 0 }, working: { v: 24, l: 1, r: 1 }, idle: { v: 0, l: .42, r: 0 } };
const twins = (lit, mode, calm = () => false) => {
let p = 0, v = 0, l = TWINS.idle.l, r = 0, goal = null, last = 0, raf = 0, off = false;
const ease = (now, to, dt, tau) => now + (to - now) * (1 - Math.exp(-dt / tau));
const put = () => { const w = lit.clientWidth, h = lit.clientHeight, c = Math.min(24, h / 2), round = 2 * (w - 2 * c) + 2 * (h - 2 * c) + 2 * Math.PI * c; const s = lit.style; s.setProperty('--b', `${(w / 2 - c) / round * 100}%`); s.setProperty('--p', `${p}%`); s.setProperty('--l', l.toFixed(3)); s.setProperty('--r', r.toFixed(3)); };
const tick = (t) => {
raf = 0; if (off) return; const dt = Math.min(.2, (t - last) / 1000 || .016); last = t;
const m = mode(), to = TWINS[m], still = calm();
l = ease(l, to.l, dt, to.l > l ? .3 : .7); r = ease(r, to.r, dt, to.r > r ? .7 : .5);
if (still) { p = 0; v = 0; }
else if (m === 'idle') { const k = 2.6; goal ??= Math.ceil((p + v / k - .01) / 50) * 50; const a = k * k * (goal - p) - 2 * k * v; v += a * dt; p += v * dt; if (Math.abs(goal - p) < .02 && Math.abs(v) < .05) { p = 0; v = 0; goal = null; } }
else { goal = null; v = ease(v, still ? 0 : to.v, dt, to.v > v ? .45 : .9); p = (p + v * dt) % 100; }
put();
if (v || goal !== null || (m !== 'idle' && !still) || Math.abs(l - to.l) > .004 || Math.abs(r - to.r) > .004) kick();
};
const kick = () => { if (!raf && !off) raf = requestAnimationFrame((t) => { if (t - last > 200) last = t - 16; tick(t); }); };
put(); kick();
return { kick, stop: () => { off = true; cancelAnimationFrame(raf); } };
};
export { twins };
