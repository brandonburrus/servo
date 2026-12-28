// The page behind the liquid glass, painted again so that the shader can sample it.

const TOPOGRAPHY_WIDTH = 1440;
const TOPOGRAPHY_HEIGHT = 900;
const GRAIN_SIZE = 180;

type Canvas = HTMLCanvasElement | OffscreenCanvas;
type Context = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

/** Everything the painting depends on, in CSS pixels, so a worker can do it. */
export interface GroundScene {
  width: number;
  height: number;
  dpr: number;
  dark: boolean;
  pageColor: string;
  strokeColor: string;
  minor: string;
  major: string;
  /** Opacity of the contours. */
  opacity: number;
}

function grainTile<C extends Canvas>(createCanvas: (width: number, height: number) => C): C {
  const tile = createCanvas(GRAIN_SIZE, GRAIN_SIZE);
  const context = tile.getContext('2d') as Context | null;
  if (!context) return tile;
  const image = context.createImageData(GRAIN_SIZE, GRAIN_SIZE);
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
  context.putImageData(image, 0, 0);
  return tile;
}

function paintContours(context: Context, scene: GroundScene): void {
  const { width, height, dpr, dark } = scene;
  context.setTransform(dpr, 0, 0, dpr, 0, 0);
  const scale = Math.max(width / TOPOGRAPHY_WIDTH, height / TOPOGRAPHY_HEIGHT);
  const matrix = new DOMMatrix()
    .translate((width - TOPOGRAPHY_WIDTH * scale) / 2, (height - TOPOGRAPHY_HEIGHT * scale) / 2)
    .scale(scale);
  context.lineCap = 'round';
  context.lineJoin = 'round';
  context.strokeStyle = scene.strokeColor;
  const stroke = (path: string, lineWidth: number, alpha: number) => {
    if (!path) return;
    const placed = new Path2D();
    placed.addPath(new Path2D(path), matrix);
    context.globalAlpha = alpha;
    context.lineWidth = lineWidth;
    context.stroke(placed);
  };
  stroke(scene.minor, 1, dark ? 0.15 : 0.26);
  stroke(scene.major, 1.25, dark ? 0.22 : 0.38);

  // The mask of `.topography`, which quiets the lines behind the hero.
  context.globalAlpha = 1;
  context.globalCompositeOperation = 'destination-in';
  const centerX = width * 0.5;
  const centerY = height * 0.44;
  const radiusX = width * 0.78;
  const radiusY = height * 0.78;
  const ratio = radiusX / radiusY;
  context.translate(centerX, centerY);
  context.scale(1, radiusY / radiusX);
  const mask = context.createRadialGradient(0, 0, 0, 0, 0, radiusX);
  mask.addColorStop(0, 'rgba(0, 0, 0, 0.55)');
  mask.addColorStop(0.62, 'rgba(0, 0, 0, 0.9)');
  mask.addColorStop(1, 'rgba(0, 0, 0, 1)');
  context.fillStyle = mask;
  context.fillRect(-centerX, -centerY * ratio, width, height * ratio);
}

/** Paints `scene` on a canvas from `createCanvas`. Null when that has no 2D context. */
export function paintGround<C extends Canvas>(
  scene: GroundScene,
  createCanvas: (width: number, height: number) => C,
): C | null {
  const { width, height, dpr } = scene;
  const pixelWidth = Math.max(1, Math.round(width * dpr));
  const pixelHeight = Math.max(1, Math.round(height * dpr));
  const canvas = createCanvas(pixelWidth, pixelHeight);
  const context = canvas.getContext('2d') as Context | null;
  if (!context) return null;

  context.fillStyle = scene.pageColor;
  context.fillRect(0, 0, pixelWidth, pixelHeight);
  context.setTransform(dpr, 0, 0, dpr, 0, 0);

  const grain = context.createPattern(grainTile(createCanvas), 'repeat');
  if (grain) {
    context.globalAlpha = scene.dark ? 0.09 : 0.06;
    context.globalCompositeOperation = 'soft-light';
    context.fillStyle = grain;
    context.fillRect(0, 0, width, height);
  }

  if (scene.minor || scene.major) {
    const contours = createCanvas(pixelWidth, pixelHeight);
    const contourContext = contours.getContext('2d') as Context | null;
    if (contourContext) {
      paintContours(contourContext, scene);
      context.globalCompositeOperation = 'source-over';
      context.globalAlpha = scene.opacity;
      context.drawImage(contours, 0, 0, width, height);
    }
  }
  return canvas;
}
