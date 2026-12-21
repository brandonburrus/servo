import { LiquidGlass, type GlassConfig } from '@ybouane/liquidglass';

const TOPOGRAPHY_WIDTH = 1440;
const TOPOGRAPHY_HEIGHT = 900;
const GRAIN_SIZE = 180;

type SurfaceKind = 'header' | 'footer' | 'search' | 'cards';

interface SurfaceSpec {
  kind: SurfaceKind;
  rootSelector: string;
  glassSelector: string;
  config: Partial<GlassConfig>;
  light?: Partial<GlassConfig>;
  dark?: Partial<GlassConfig>;
  optional?: boolean;
}

interface SurfaceEntry {
  spec: SurfaceSpec;
  root: HTMLElement;
  glasses: HTMLElement[];
  ground: HTMLCanvasElement;
  config: Partial<GlassConfig>;
  instance?: LiquidGlass;
  lastVersion: number;
  lastWidth: number;
  lastHeight: number;
}

const BASE_GLASS: Partial<GlassConfig> = {
  blurAmount: 0.16,
  refraction: 0.3,
  chromAberration: 0.012,
  edgeHighlight: 0.07,
  specular: 0.12,
  fresnel: 0.22,
  distortion: 0.01,
  saturation: 0.03,
  tintStrength: 0.15,
  brightness: 0,
  opacity: 1,
  shadowOpacity: 0.1,
  shadowSpread: 16,
  shadowOffsetY: 2,
  cornerRadius: 16,
  zRadius: 9,
};

const LIGHT_GLASS: Partial<GlassConfig> = {
  brightness: -0.06,
  tintStrength: 0.06,
};

const DARK_GLASS: Partial<GlassConfig> = {
  brightness: 0.03,
  tintStrength: 0.16,
};

function isDarkTheme(): boolean {
  return document.documentElement.dataset.theme === 'dark';
}

function configFor(spec: SurfaceSpec, dark: boolean): Partial<GlassConfig> {
  return {
    ...BASE_GLASS,
    ...spec.config,
    ...(dark ? DARK_GLASS : LIGHT_GLASS),
    ...(dark ? spec.dark : spec.light),
  };
}

const SURFACES: SurfaceSpec[] = [
  {
    kind: 'header',
    rootSelector: '.liquid-root--header',
    glassSelector: '.liquid-surface--header',
    config: {
      cornerRadius: 0,
      shadowOpacity: 0.1,
      shadowSpread: 14,
      shadowOffsetY: 2,
    },
  },
  {
    kind: 'footer',
    rootSelector: '.liquid-root--footer',
    glassSelector: '.liquid-surface--footer',
    config: {
      cornerRadius: 0,
      shadowOpacity: 0.08,
      shadowSpread: 14,
      shadowOffsetY: 2,
    },
  },
  {
    kind: 'cards',
    rootSelector: '.liquid-root--cards',
    glassSelector: '.area-card',
    config: {
      cornerRadius: 18,
      blurAmount: 0.18,
      refraction: 0.28,
      chromAberration: 0.01,
      zRadius: 12,
      shadowOpacity: 0.14,
      shadowSpread: 18,
      shadowOffsetY: 6,
    },
    optional: true,
  },
  {
    kind: 'search',
    rootSelector: '.liquid-root--search',
    glassSelector: '.search-dialog',
    config: {
      cornerRadius: 22,
      blurAmount: 0.2,
      refraction: 0.32,
      fresnel: 0.26,
      edgeHighlight: 0.08,
      specular: 0.14,
      zRadius: 16,
      shadowOpacity: 0.22,
      shadowSpread: 20,
      shadowOffsetY: 10,
    },
    light: { brightness: -0.02 },
    dark: { brightness: 0.04 },
  },
];

function waitForPromise(
  promise: Promise<unknown>,
  timeoutMs: number,
  signal: AbortSignal,
): Promise<void> {
  return new Promise((resolve) => {
    if (signal.aborted) {
      resolve();
      return;
    }
    let timer = 0;
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      window.clearTimeout(timer);
      signal.removeEventListener('abort', finish);
      resolve();
    };
    timer = window.setTimeout(finish, timeoutMs);
    signal.addEventListener('abort', finish, { once: true });
    promise.then(finish, finish);
  });
}

async function waitForEntrance(signal: AbortSignal): Promise<void> {
  if (!document.body.classList.contains('has-landing-entrance')) return;
  if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const header = document.querySelector<HTMLElement>('.site-header');
  if (!header || typeof header.getAnimations !== 'function') return;
  const titlebar = header
    .getAnimations()
    .find(
      (animation) =>
        (animation as Animation & { animationName?: string }).animationName === 'titlebar-in',
    );
  if (!titlebar) return;
  await waitForPromise(titlebar.finished.catch(() => undefined), 3200, signal);
}

async function waitForTopography(signal: AbortSignal): Promise<void> {
  const root = document.querySelector<HTMLElement>('[data-topography]');
  if (!root) return;
  const hasPaths = () => Boolean(root.querySelector('[data-topography-minor]')?.getAttribute('d'));
  if (root.dataset.ready === 'true' || hasPaths()) return;

  await new Promise<void>((resolve) => {
    let observer: MutationObserver | null = null;
    let timer = 0;
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      observer?.disconnect();
      window.clearTimeout(timer);
      signal.removeEventListener('abort', finish);
      resolve();
    };
    observer = new MutationObserver(() => {
      if (root.dataset.ready === 'true' || hasPaths()) finish();
    });
    observer.observe(root, {
      attributes: true,
      attributeFilter: ['data-ready', 'd'],
      subtree: true,
    });
    timer = window.setTimeout(finish, 1000);
    signal.addEventListener('abort', finish, { once: true });
    if (signal.aborted) finish();
  });
}

function prefersSolidGlass(): boolean {
  return (
    window.matchMedia('(prefers-reduced-transparency: reduce)').matches ||
    window.matchMedia('(prefers-contrast: more)').matches ||
    window.matchMedia('(forced-colors: active)').matches
  );
}

function supportsLiquidGlass(): boolean {
  if (!('Path2D' in window) || !('DOMMatrix' in window)) return false;
  if (typeof ResizeObserver === 'undefined') return false;
  const canvas = document.createElement('canvas');
  const gl =
    canvas.getContext('webgl2') ?? canvas.getContext('webgl') ?? canvas.getContext('experimental-webgl');
  if (!gl) return false;
  if ('getExtension' in gl) {
    const loseContext = gl.getExtension('WEBGL_lose_context');
    loseContext?.loseContext();
  }
  return true;
}

class GroundPainter {
  readonly ready: boolean;
  private readonly entries: SurfaceEntry[];
  private readonly scene: HTMLCanvasElement;
  private readonly sceneCtx: CanvasRenderingContext2D | null;
  private readonly topo: HTMLCanvasElement;
  private readonly topoCtx: CanvasRenderingContext2D | null;
  private grainTile: HTMLCanvasElement | null = null;
  private version = 0;
  private width = 0;
  private height = 0;
  private dpr = 1;

  constructor(entries: SurfaceEntry[]) {
    this.entries = entries;
    this.scene = document.createElement('canvas');
    this.sceneCtx = this.scene.getContext('2d');
    this.topo = document.createElement('canvas');
    this.topoCtx = this.topo.getContext('2d');
    this.ready = Boolean(this.sceneCtx && this.topoCtx);
  }

  renderScene(): void {
    if (!this.sceneCtx || !this.topoCtx) return;

    const viewportWidth = Math.max(1, document.documentElement.clientWidth || window.innerWidth);
    const viewportHeight = Math.max(1, window.innerHeight);
    const dpr = Math.max(1, window.devicePixelRatio || 1);
    this.width = viewportWidth;
    this.height = viewportHeight;
    this.dpr = dpr;

    const pixelWidth = Math.max(1, Math.round(viewportWidth * dpr));
    const pixelHeight = Math.max(1, Math.round(viewportHeight * dpr));
    if (this.scene.width !== pixelWidth || this.scene.height !== pixelHeight) {
      this.scene.width = pixelWidth;
      this.scene.height = pixelHeight;
    }
    if (this.topo.width !== pixelWidth || this.topo.height !== pixelHeight) {
      this.topo.width = pixelWidth;
      this.topo.height = pixelHeight;
    }

    const rootStyles = getComputedStyle(document.documentElement);
    const pageColor = getComputedStyle(document.body).backgroundColor;
    const dark = document.documentElement.dataset.theme === 'dark';

    const scene = this.sceneCtx;
    scene.setTransform(1, 0, 0, 1, 0, 0);
    scene.globalAlpha = 1;
    scene.globalCompositeOperation = 'source-over';
    scene.clearRect(0, 0, pixelWidth, pixelHeight);
    scene.fillStyle = pageColor;
    scene.fillRect(0, 0, pixelWidth, pixelHeight);

    const grain = this.createGrainPattern(scene);
    if (grain) {
      scene.save();
      scene.setTransform(dpr, 0, 0, dpr, 0, 0);
      scene.globalAlpha = dark ? 0.09 : 0.06;
      scene.globalCompositeOperation = 'soft-light';
      if (scene.globalCompositeOperation !== 'soft-light') {
        scene.globalCompositeOperation = 'overlay';
      }
      scene.fillStyle = grain;
      scene.fillRect(0, 0, viewportWidth, viewportHeight);
      scene.restore();
    }

    const topography = document.querySelector<HTMLElement>('[data-topography]');
    const minorPath = topography?.querySelector('[data-topography-minor]')?.getAttribute('d') ?? '';
    const majorPath = topography?.querySelector('[data-topography-major]')?.getAttribute('d') ?? '';

    if (topography && (minorPath || majorPath)) {
      const topo = this.topoCtx;
      topo.setTransform(1, 0, 0, 1, 0, 0);
      topo.globalAlpha = 1;
      topo.globalCompositeOperation = 'source-over';
      topo.clearRect(0, 0, pixelWidth, pixelHeight);
      topo.setTransform(dpr, 0, 0, dpr, 0, 0);

      const scale = Math.max(viewportWidth / TOPOGRAPHY_WIDTH, viewportHeight / TOPOGRAPHY_HEIGHT);
      const offsetX = (viewportWidth - TOPOGRAPHY_WIDTH * scale) / 2;
      const offsetY = (viewportHeight - TOPOGRAPHY_HEIGHT * scale) / 2;
      const matrix = new DOMMatrix().translate(offsetX, offsetY).scale(scale);
      const strokeColor =
        rootStyles.getPropertyValue('--dim').trim() || (dark ? '#a3adbc' : '#566173');

      topo.lineCap = 'round';
      topo.lineJoin = 'round';
      topo.strokeStyle = strokeColor;
      const strokePath = (d: string, width: number, alpha: number) => {
        if (!d) return;
        const transformed = new Path2D();
        transformed.addPath(new Path2D(d), matrix);
        topo.globalAlpha = alpha;
        topo.lineWidth = width;
        topo.stroke(transformed);
      };
      strokePath(minorPath, 1, dark ? 0.15 : 0.26);
      strokePath(majorPath, 1.25, dark ? 0.22 : 0.38);

      topo.globalAlpha = 1;
      topo.globalCompositeOperation = 'destination-in';
      const centerX = viewportWidth * 0.5;
      const centerY = viewportHeight * 0.44;
      const radiusX = viewportWidth * 0.78;
      const radiusY = viewportHeight * 0.78;
      const yRatio = radiusX / radiusY;
      topo.save();
      topo.translate(centerX, centerY);
      topo.scale(1, radiusY / radiusX);
      const mask = topo.createRadialGradient(0, 0, 0, 0, 0, radiusX);
      mask.addColorStop(0, 'rgba(0, 0, 0, 0.55)');
      mask.addColorStop(0.62, 'rgba(0, 0, 0, 0.9)');
      mask.addColorStop(1, 'rgba(0, 0, 0, 1)');
      topo.fillStyle = mask;
      topo.fillRect(-centerX, -centerY * yRatio, viewportWidth, viewportHeight * yRatio);
      topo.restore();
      topo.globalCompositeOperation = 'source-over';

      const opacity = Number.parseFloat(
        getComputedStyle(topography).getPropertyValue('--topography-opacity'),
      );
      const topoOpacity = Number.isFinite(opacity) ? Math.min(1, Math.max(0, opacity)) : 0.42;
      scene.save();
      scene.setTransform(dpr, 0, 0, dpr, 0, 0);
      scene.globalAlpha = topoOpacity;
      scene.drawImage(this.topo, 0, 0, viewportWidth, viewportHeight);
      scene.restore();
    }

    this.version += 1;
  }

  paintSurface(entry: SurfaceEntry): boolean {
    if (!this.ready) return false;
    const context = entry.ground.getContext('2d');
    if (!context) return false;

    const pixelWidth = Math.max(1, Math.round(this.width * this.dpr));
    const pixelHeight = Math.max(1, Math.round(this.height * this.dpr));
    entry.ground.style.width = `${this.width}px`;
    entry.ground.style.height = `${this.height}px`;

    if (context.canvas.width !== pixelWidth || context.canvas.height !== pixelHeight) {
      context.canvas.width = pixelWidth;
      context.canvas.height = pixelHeight;
    }

    const unchanged =
      entry.lastVersion === this.version &&
      entry.lastWidth === pixelWidth &&
      entry.lastHeight === pixelHeight;
    if (unchanged) return false;

    context.setTransform(1, 0, 0, 1, 0, 0);
    context.globalAlpha = 1;
    context.globalCompositeOperation = 'source-over';
    context.clearRect(0, 0, pixelWidth, pixelHeight);
    context.drawImage(this.scene, 0, 0);

    entry.lastVersion = this.version;
    entry.lastWidth = pixelWidth;
    entry.lastHeight = pixelHeight;
    return true;
  }

  paintAll(): void {
    for (const entry of this.entries) this.paintSurface(entry);
  }

  dispose(): void {
    this.scene.width = 0;
    this.scene.height = 0;
    this.topo.width = 0;
    this.topo.height = 0;
    this.grainTile = null;
  }

  private createGrainPattern(context: CanvasRenderingContext2D): CanvasPattern | null {
    if (!this.grainTile) {
      const tile = document.createElement('canvas');
      tile.width = GRAIN_SIZE;
      tile.height = GRAIN_SIZE;
      const tileContext = tile.getContext('2d');
      if (!tileContext) return null;
      const image = tileContext.createImageData(GRAIN_SIZE, GRAIN_SIZE);
      let seed = 0x9e3779b9;
      const next = () => {
        seed = (seed + 0x6d2b79f5) | 0;
        let value = Math.imul(seed ^ (seed >>> 15), 1 | seed);
        value = (value + Math.imul(value ^ (value >>> 7), 61 | value)) ^ value;
        return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
      };
      for (let index = 0; index < image.data.length; index += 4) {
        const channel = Math.max(0, Math.min(255, Math.round(128 + (next() * 2 - 1) * 110)));
        image.data[index] = channel;
        image.data[index + 1] = channel;
        image.data[index + 2] = channel;
        image.data[index + 3] = 255;
      }
      tileContext.putImageData(image, 0, 0);
      this.grainTile = tile;
    }
    return context.createPattern(this.grainTile, 'repeat');
  }
}

function configureSurface(spec: SurfaceSpec): SurfaceEntry | null {
  const root = document.querySelector<HTMLElement>(spec.rootSelector);
  const glasses = root
    ? Array.from(root.querySelectorAll<HTMLElement>(`:scope > ${spec.glassSelector}`))
    : [];
  if (!root || glasses.length === 0) return null;

  const ground = document.createElement('canvas');
  ground.className = 'liquid-ground';
  ground.setAttribute('aria-hidden', 'true');
  root.prepend(ground);

  const config = configFor(spec, isDarkTheme());
  for (const glass of glasses) glass.dataset.config = JSON.stringify(config);

  return {
    spec,
    root,
    glasses,
    ground,
    config,
    lastVersion: -1,
    lastWidth: -1,
    lastHeight: -1,
  };
}

function cleanupSurfaces(entries: SurfaceEntry[]): void {
  for (const entry of entries) {
    entry.ground.remove();
    for (const glass of entry.glasses) {
      for (const child of Array.from(glass.children)) {
        if (child instanceof HTMLCanvasElement) child.remove();
      }
      glass.style.removeProperty('position');
      glass.style.removeProperty('overflow');
      glass.style.removeProperty('touch-action');
      glass.removeAttribute('data-config');
    }
    entry.root.style.removeProperty('user-select');
    entry.root.style.removeProperty('-webkit-user-select');
  }
}

let dispose: (() => void) | null = null;

function boot(): void {
  dispose?.();
  dispose = null;

  if (!supportsLiquidGlass() || prefersSolidGlass()) return;

  const controller = new AbortController();
  const { signal } = controller;
  const entries: SurfaceEntry[] = [];
  const cleanups: (() => void)[] = [];
  let painter: GroundPainter | null = null;
  let fullFrame = 0;
  let footerFrame = 0;
  let cardsFrame = 0;
  let cancelled = false;
  let tornDown = false;

  const teardown = () => {
    if (tornDown) return;
    tornDown = true;
    cancelled = true;
    controller.abort();
    document.documentElement.classList.remove('has-liquid-glass');
    if (fullFrame) window.cancelAnimationFrame(fullFrame);
    if (footerFrame) window.cancelAnimationFrame(footerFrame);
    if (cardsFrame) window.cancelAnimationFrame(cardsFrame);
    fullFrame = 0;
    footerFrame = 0;
    cardsFrame = 0;
    for (const cleanup of cleanups) cleanup();
    cleanups.length = 0;
    for (const entry of entries) {
      try {
        entry.instance?.destroy();
      } catch {
        // Ignore teardown errors during navigation.
      }
      entry.instance = undefined;
    }
    cleanupSurfaces(entries);
    entries.length = 0;
    painter?.dispose();
    painter = null;
    if (dispose === teardown) dispose = null;
  };
  dispose = teardown;

  const start = async () => {
    await waitForEntrance(signal);
    if (cancelled) return;

    await waitForTopography(signal);
    if (cancelled) return;

    if (!supportsLiquidGlass() || prefersSolidGlass()) return;

    for (const spec of SURFACES) {
      const entry = configureSurface(spec);
      if (!entry) {
        if (spec.optional) continue;
        cleanupSurfaces(entries);
        entries.length = 0;
        teardown();
        return;
      }
      entries.push(entry);
    }

    painter = new GroundPainter(entries);
    if (!painter.ready) {
      painter.dispose();
      painter = null;
      teardown();
      return;
    }

    const currentPainter = painter;
    const markAll = () => {
      for (const entry of entries) entry.instance?.markChanged();
    };
    const refreshAll = () => {
      if (cancelled || !painter) return;
      painter.renderScene();
      painter.paintAll();
      markAll();
    };
    const scheduleRefresh = () => {
      if (cancelled || fullFrame) return;
      fullFrame = window.requestAnimationFrame(() => {
        fullFrame = 0;
        if (!cancelled) refreshAll();
      });
    };

    refreshAll();

    let darkTheme = isDarkTheme();
    const syncTheme = () => {
      const nextDark = isDarkTheme();
      if (nextDark === darkTheme) return;
      darkTheme = nextDark;
      for (const entry of entries) {
        entry.config = configFor(entry.spec, darkTheme);
        for (const glass of entry.glasses) {
          glass.dataset.config = JSON.stringify(entry.config);
        }
      }
    };

    const themeObserver = new MutationObserver(() => {
      syncTheme();
      scheduleRefresh();
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });
    cleanups.push(() => themeObserver.disconnect());

    window.addEventListener('resize', scheduleRefresh, { signal, passive: true });
    window.visualViewport?.addEventListener('resize', scheduleRefresh, { signal, passive: true });

    const resizeObserver = new ResizeObserver(scheduleRefresh);
    for (const entry of entries) resizeObserver.observe(entry.root);
    cleanups.push(() => resizeObserver.disconnect());

    const footerEntry = entries.find((entry) => entry.spec.kind === 'footer');
    if (footerEntry) {
      const updateFooter = () => {
        footerFrame = 0;
        if (cancelled || !painter) return;
        const rect = footerEntry.root.getBoundingClientRect();
        if (rect.bottom <= 0 || rect.top >= window.innerHeight) return;
        footerEntry.instance?.markChanged();
      };
      window.addEventListener(
        'scroll',
        () => {
          if (footerFrame) return;
          footerFrame = window.requestAnimationFrame(updateFooter);
        },
        { signal, passive: true },
      );
      cleanups.push(() => {
        if (footerFrame) window.cancelAnimationFrame(footerFrame);
        footerFrame = 0;
      });
    }

    const cardsEntry = entries.find((entry) => entry.spec.kind === 'cards');
    if (cardsEntry) {
      const updateCards = () => {
        cardsFrame = 0;
        if (cancelled || !painter) return;
        const rect = cardsEntry.root.getBoundingClientRect();
        if (rect.bottom <= 0 || rect.top >= window.innerHeight) return;
        cardsEntry.instance?.markChanged();
      };
      window.addEventListener(
        'scroll',
        () => {
          if (cardsFrame) return;
          cardsFrame = window.requestAnimationFrame(updateCards);
        },
        { signal, passive: true },
      );
      cleanups.push(() => {
        if (cardsFrame) window.cancelAnimationFrame(cardsFrame);
        cardsFrame = 0;
      });
    }

    const searchEntry = entries.find((entry) => entry.spec.kind === 'search');
    if (searchEntry && searchEntry.glasses[0] instanceof HTMLDialogElement) {
      const dialog = searchEntry.glasses[0];
      let dialogTimer = 0;
      const markSearch = () => {
        if (!cancelled) searchEntry.instance?.markChanged();
      };
      const dialogObserver = new MutationObserver(() => {
        if (!dialog.open) return;
        window.requestAnimationFrame(markSearch);
        window.clearTimeout(dialogTimer);
        dialogTimer = window.setTimeout(markSearch, 260);
      });
      dialogObserver.observe(dialog, { attributes: true, attributeFilter: ['open'] });
      dialog.addEventListener(
        'animationend',
        (event) => {
          if ((event as AnimationEvent).animationName === 'search-in') markSearch();
        },
        { signal },
      );
      cleanups.push(() => {
        dialogObserver.disconnect();
        window.clearTimeout(dialogTimer);
      });
    }

    document.fonts?.ready.then(() => {
      if (!cancelled) scheduleRefresh();
    });

    try {
      for (const entry of entries) {
        if (cancelled) return;
        const instance = await LiquidGlass.init({
          root: entry.root,
          glassElements: entry.glasses,
          defaults: entry.config,
        });
        if (cancelled) {
          instance.destroy();
          return;
        }
        entry.instance = instance;
        entry.root.style.removeProperty('user-select');
        entry.root.style.removeProperty('-webkit-user-select');
      }
      if (cancelled) return;
      document.documentElement.classList.add('has-liquid-glass');
      currentPainter.paintAll();
      markAll();
    } catch {
      teardown();
    }
  };

  void start();
}

const lifecycle = window as Window & { __servoLiquidGlassLifecycle?: boolean };
if (!lifecycle.__servoLiquidGlassLifecycle) {
  lifecycle.__servoLiquidGlassLifecycle = true;

  for (const query of [
    '(prefers-reduced-transparency: reduce)',
    '(prefers-contrast: more)',
    '(forced-colors: active)',
  ]) {
    window.matchMedia(query).addEventListener('change', () => boot());
  }

  let routeBooted = false;
  document.addEventListener('astro:before-swap', () => {
    routeBooted = false;
    dispose?.();
  });
  document.addEventListener('astro:after-swap', () => {
    routeBooted = true;
    boot();
  });
  document.addEventListener('astro:page-load', () => {
    if (routeBooted) return;
    routeBooted = true;
    boot();
  });
  if (document.readyState === 'loading') {
    document.addEventListener(
      'DOMContentLoaded',
      () => {
        if (routeBooted) return;
        routeBooted = true;
        boot();
      },
      { once: true },
    );
  } else if (!routeBooted) {
    routeBooted = true;
    boot();
  }
}
