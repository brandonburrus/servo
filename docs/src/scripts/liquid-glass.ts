import { paintGround, type GroundScene } from '../lib/ground';
import type { GroundReply, GroundRequest } from '../lib/ground.worker';

interface SurfaceSpec {
  kind: 'header' | 'footer' | 'cards' | 'search';
  rootSelector: string;
  glassSelector: string;
  optional?: boolean;
}

interface GlassLook {
  tint: number;
  hoverTint?: number;
  brightness: number;
  saturation: number;
  blurMix: number;
  refraction: number;
  chroma: number;
  lens: number;
  radius: number;
  highlight: number;
  topHighlight?: boolean;
  shadowAlpha: number;
  shadowSpread: number;
  shadowInset: number;
  shadowOffsetY: number;
  accentRing?: boolean;
}

type Rgb = [number, number, number];

interface Palette {
  tint: Rgb;
  accent: Rgb;
  shadow: Rgb;
}

interface GlassTarget {
  element: HTMLElement;
  canvas: HTMLCanvasElement;
  ctx: CanvasRenderingContext2D;
  width: number;
  height: number;
  hovered: boolean;
}

interface SurfaceEntry {
  spec: SurfaceSpec;
  root: HTMLElement;
  targets: GlassTarget[];
}

interface BlurTarget {
  texture: WebGLTexture | null;
  framebuffer: WebGLFramebuffer | null;
  width: number;
  height: number;
}

interface PanelParams {
  pixelWidth: number;
  pixelHeight: number;
  viewport: [number, number];
  center: [number, number];
  localOffset: [number, number];
  size: [number, number];
  radius: number;
  dpr: number;
  tintColor: Rgb;
  accent: Rgb;
  tint: number;
  brightness: number;
  saturation: number;
  blurMix: number;
  refraction: number;
  chroma: number;
  lens: number;
  highlight: number;
  topHighlight: number;
  shadowAlpha: number;
  shadowSpread: number;
  shadowInset: number;
  shadowOffsetY: number;
  shadowColor: Rgb;
  hover: number;
}

interface Ground extends GroundScene {
  image: TexImageSource;
}

type GL = WebGLRenderingContext | WebGL2RenderingContext;

const SHADOW_PAD = 32;
const BLUR_TEXEL_CSS = 3;

const SURFACES: SurfaceSpec[] = [
  { kind: 'header', rootSelector: '.liquid-root--header', glassSelector: '.site-header', optional: true },
  { kind: 'footer', rootSelector: '.liquid-root--footer', glassSelector: '.site-footer', optional: true },
  { kind: 'cards', rootSelector: '.liquid-root--cards', glassSelector: '.area-card', optional: true },
  { kind: 'search', rootSelector: '.liquid-root--search', glassSelector: '.search-dialog', optional: true },
];

const LOOKS: Record<SurfaceSpec['kind'], { light: GlassLook; dark: GlassLook }> = {
  header: {
    light: {
      tint: 0.3,
      brightness: -0.01,
      saturation: 1.06,
      blurMix: 0.42,
      refraction: 13,
      chroma: 1,
      lens: 20,
      radius: 0,
      highlight: 0.42,
      topHighlight: false,
      shadowAlpha: 0,
      shadowSpread: 38,
      shadowInset: 26,
      shadowOffsetY: 16,
    },
    dark: {
      tint: 0.55,
      brightness: 0.035,
      saturation: 1.06,
      blurMix: 0.42,
      refraction: 13,
      chroma: 1,
      lens: 20,
      radius: 0,
      highlight: 0.11,
      topHighlight: false,
      shadowAlpha: 0,
      shadowSpread: 38,
      shadowInset: 26,
      shadowOffsetY: 16,
    },
  },
  footer: {
    light: {
      tint: 0.3,
      brightness: -0.01,
      saturation: 1.06,
      blurMix: 0.42,
      refraction: 13,
      chroma: 1,
      lens: 20,
      radius: 0,
      highlight: 0.42,
      shadowAlpha: 0.18,
      shadowSpread: 38,
      shadowInset: 26,
      shadowOffsetY: 16,
    },
    dark: {
      tint: 0.55,
      brightness: 0.035,
      saturation: 1.06,
      blurMix: 0.42,
      refraction: 13,
      chroma: 1,
      lens: 20,
      radius: 0,
      highlight: 0.11,
      shadowAlpha: 0.14,
      shadowSpread: 38,
      shadowInset: 26,
      shadowOffsetY: 16,
    },
  },
  cards: {
    light: {
      tint: 0.3,
      hoverTint: 0.42,
      brightness: -0.01,
      saturation: 1.06,
      blurMix: 0.42,
      refraction: 13,
      chroma: 1,
      lens: 20,
      radius: 18,
      highlight: 0.42,
      shadowAlpha: 0.18,
      shadowSpread: 38,
      shadowInset: 26,
      shadowOffsetY: 16,
      accentRing: true,
    },
    dark: {
      tint: 0.55,
      hoverTint: 0.64,
      brightness: 0.035,
      saturation: 1.06,
      blurMix: 0.42,
      refraction: 13,
      chroma: 1,
      lens: 20,
      radius: 18,
      highlight: 0.11,
      shadowAlpha: 0.14,
      shadowSpread: 38,
      shadowInset: 26,
      shadowOffsetY: 16,
      accentRing: true,
    },
  },
  search: {
    light: {
      tint: 0.78,
      brightness: -0.01,
      saturation: 1.02,
      blurMix: 0.9,
      refraction: 12,
      chroma: 1,
      lens: 18,
      radius: 18,
      highlight: 0.4,
      shadowAlpha: 0.22,
      shadowSpread: 32,
      shadowInset: 18,
      shadowOffsetY: 14,
    },
    dark: {
      tint: 0.86,
      brightness: 0.035,
      saturation: 1.02,
      blurMix: 0.9,
      refraction: 12,
      chroma: 1,
      lens: 18,
      radius: 18,
      highlight: 0.08,
      shadowAlpha: 0.18,
      shadowSpread: 32,
      shadowInset: 18,
      shadowOffsetY: 14,
    },
  },
};

const BLUR_VS = `
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
  v_uv = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

const BLUR_FS = `
precision mediump float;
uniform sampler2D u_tex;
uniform vec2 u_step;
varying vec2 v_uv;
void main() {
  vec4 sum = vec4(0.0);
  sum += texture2D(u_tex, v_uv + u_step * -3.0) * 0.045;
  sum += texture2D(u_tex, v_uv + u_step * -2.0) * 0.11;
  sum += texture2D(u_tex, v_uv + u_step * -1.0) * 0.19;
  sum += texture2D(u_tex, v_uv) * 0.29;
  sum += texture2D(u_tex, v_uv + u_step * 1.0) * 0.19;
  sum += texture2D(u_tex, v_uv + u_step * 2.0) * 0.11;
  sum += texture2D(u_tex, v_uv + u_step * 3.0) * 0.045;
  gl_FragColor = sum / 0.9;
}
`;

const PANEL_VS = `
attribute vec2 a_pos;
uniform vec2 u_outCss;
varying vec2 v_px;
void main() {
  vec2 t = a_pos * 0.5 + 0.5;
  v_px = vec2(t.x * u_outCss.x, (1.0 - t.y) * u_outCss.y);
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

const PANEL_FS = `
precision highp float;
uniform vec2 u_outCss;
uniform sampler2D u_bg;
uniform sampler2D u_blur;
uniform vec2 u_viewport;
uniform vec2 u_center;
uniform vec2 u_localOffset;
uniform vec2 u_size;
uniform float u_radius;
uniform float u_dpr;
uniform vec3 u_tintColor;
uniform vec3 u_accent;
uniform float u_tint;
uniform float u_brightness;
uniform float u_saturation;
uniform float u_blurMix;
uniform float u_refraction;
uniform float u_chroma;
uniform float u_lens;
uniform float u_highlight;
uniform float u_topHighlight;
uniform float u_shadowAlpha;
uniform float u_shadowSpread;
uniform float u_shadowInset;
uniform float u_shadowOffsetY;
uniform vec3 u_shadowColor;
uniform float u_hover;
varying vec2 v_px;

float sdRoundBox(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + vec2(r);
  return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

vec4 samplePanel(vec2 cssPoint) {
  vec2 uv = cssPoint / u_viewport;
  vec3 sharp = texture2D(u_bg, uv).rgb;
  vec3 soft = texture2D(u_blur, uv).rgb;
  return vec4(mix(sharp, soft, u_blurMix), 1.0);
}

void main() {
  vec2 p = v_px - u_outCss * 0.5 - u_localOffset;
  vec2 halfSize = u_size * 0.5;
  float r = min(u_radius, min(halfSize.x, halfSize.y));
  float sdf = sdRoundBox(p, halfSize, r);
  float inside = 1.0 - smoothstep(-0.7, 0.7, sdf);
  float d = max(-sdf, 0.0);
  vec2 grad = vec2(
    sdRoundBox(p + vec2(0.5, 0.0), halfSize, r) - sdRoundBox(p - vec2(0.5, 0.0), halfSize, r),
    sdRoundBox(p + vec2(0.0, 0.5), halfSize, r) - sdRoundBox(p - vec2(0.0, 0.5), halfSize, r)
  );
  float gradLen = length(grad);
  vec2 n = gradLen > 1e-4 ? grad / gradLen : vec2(0.0);
  float lens = 1.0 - smoothstep(0.0, u_lens, d);
  float lens2 = lens * lens;

  vec2 baseCss = u_center + p;
  vec3 color = samplePanel(baseCss + n * lens2 * u_refraction).rgb;

  if (u_chroma > 0.01) {
    vec2 split = n * lens2 * u_chroma;
    float red = samplePanel(baseCss + split * 1.6 + n * lens2 * u_refraction).r;
    float blue = samplePanel(baseCss - split * 1.6 + n * lens2 * u_refraction).b;
    color = vec3(mix(color.r, red, 0.75), color.g, mix(color.b, blue, 0.75));
  }

  float lum = dot(color, vec3(0.2126, 0.7152, 0.0722));
  color = clamp(mix(vec3(lum), color, u_saturation) + u_brightness, 0.0, 1.0);
  color = mix(color, u_tintColor, u_tint);

  float topDist = max(p.y + halfSize.y, 0.0);
  float topLine = (1.0 - smoothstep(0.0, 1.8, topDist)) * u_topHighlight;
  float rim = (1.0 - smoothstep(0.0, 1.1, d)) * (0.45 + 0.55 * (-n.y));
  color += vec3(1.0) * (topLine * u_highlight + rim * u_highlight * 0.35);

  float ring = 1.0 - smoothstep(0.35, 0.95, abs(d - 0.9));
  color = mix(color, u_accent, ring * u_hover * 0.9);

  vec2 shadowPoint = p - vec2(0.0, u_shadowOffsetY);
  vec2 shadowHalf = max(halfSize - vec2(u_shadowInset), vec2(0.0));
  float shadowRadius = min(r, min(shadowHalf.x, shadowHalf.y));
  float shadowSdf = sdRoundBox(shadowPoint, shadowHalf, shadowRadius);
  float shadow = 1.0 - smoothstep(-1.0, u_shadowSpread + 1.0, shadowSdf);
  shadow = shadow * shadow * u_shadowAlpha;

  vec3 outColor = mix(u_shadowColor * shadow, color, inside);
  float outAlpha = shadow + inside * (1.0 - shadow);
  gl_FragColor = vec4(outColor, outAlpha);
}
`;

function parseColor(value: string, fallback: Rgb): Rgb {
  const input = value.trim();
  const hex = input.match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/i);
  if (hex) {
    const digits = hex[1];
    if (digits.length === 3) {
      return [
        parseInt(digits[0] + digits[0], 16) / 255,
        parseInt(digits[1] + digits[1], 16) / 255,
        parseInt(digits[2] + digits[2], 16) / 255,
      ];
    }
    const int = parseInt(digits, 16);
    return [((int >> 16) & 255) / 255, ((int >> 8) & 255) / 255, (int & 255) / 255];
  }
  const rgb = input.match(/^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/i);
  if (rgb) {
    return [Number(rgb[1]) / 255, Number(rgb[2]) / 255, Number(rgb[3]) / 255];
  }
  return fallback;
}

function readPalette(): Palette {
  const styles = getComputedStyle(document.documentElement);
  const dark = document.documentElement.dataset.theme === 'dark';
  return {
    tint: parseColor(
      styles.getPropertyValue('--surface-strong'),
      dark ? [0.118, 0.145, 0.188] : [0.953, 0.965, 0.98],
    ),
    accent: parseColor(styles.getPropertyValue('--accent'), dark ? [0.192, 0.714, 0.655] : [0.055, 0.455, 0.42]),
    shadow: parseColor(styles.getPropertyValue('--glass-shadow'), dark ? [0.0, 0.0, 0.0] : [0.11, 0.14, 0.19]),
  };
}

function isDarkTheme(): boolean {
  return document.documentElement.dataset.theme === 'dark';
}

function prefersSolidGlass(): boolean {
  return (
    window.matchMedia('(prefers-reduced-transparency: reduce)').matches ||
    window.matchMedia('(prefers-contrast: more)').matches ||
    window.matchMedia('(forced-colors: active)').matches
  );
}

function supportsLiquidGlass(): boolean {
  return (
    typeof Path2D !== 'undefined' && typeof DOMMatrix !== 'undefined' && typeof ResizeObserver !== 'undefined'
  );
}

function getLook(kind: SurfaceSpec['kind'], dark: boolean): GlassLook {
  return LOOKS[kind][dark ? 'dark' : 'light'];
}

function startProgram(gl: GL, vertexSource: string, fragmentSource: string): WebGLProgram {
  const program = gl.createProgram();
  if (!program) throw new Error('WebGL program allocation failed');
  for (const [type, source] of [
    [gl.VERTEX_SHADER, vertexSource],
    [gl.FRAGMENT_SHADER, fragmentSource],
  ] as const) {
    const shader = gl.createShader(type);
    if (!shader) throw new Error('WebGL shader allocation failed');
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(program);
  return program;
}

/** Waits until the driver has compiled the programs, since asking for the result sooner blocks the page. */
async function finishPrograms(gl: GL, programs: WebGLProgram[]): Promise<void> {
  const parallel = gl.getExtension('KHR_parallel_shader_compile');
  if (parallel) {
    const deadline = performance.now() + 1000;
    const compiling = () =>
      programs.some((program) => !gl.getProgramParameter(program, parallel.COMPLETION_STATUS_KHR));
    while (compiling() && performance.now() < deadline) {
      await new Promise((resolve) => window.setTimeout(resolve, 8));
    }
  }
  for (const program of programs) {
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      throw new Error(gl.getProgramInfoLog(program) ?? 'unknown link error');
    }
  }
}

class GlassRenderer {
  readonly canvas: HTMLCanvasElement;
  onContextLost: (() => void) | null = null;
  private readonly gl: GL;
  private readonly panelProgram: WebGLProgram;
  private readonly blurProgram: WebGLProgram;
  private readonly quadBuffer: WebGLBuffer;
  private readonly panelAttrib: number;
  private readonly blurAttrib: number;
  private readonly bgTexture: WebGLTexture;
  private readonly blurA: BlurTarget = { texture: null, framebuffer: null, width: 0, height: 0 };
  private readonly blurB: BlurTarget = { texture: null, framebuffer: null, width: 0, height: 0 };
  private readonly panelUniforms: Record<string, WebGLUniformLocation | null>;
  private readonly blurUniforms: { tex: WebGLUniformLocation | null; step: WebGLUniformLocation | null };
  private disposed = false;
  private readonly handleContextLost = (event: Event) => {
    event.preventDefault();
    this.onContextLost?.();
  };

  static async create(): Promise<GlassRenderer | null> {
    const canvas = document.createElement('canvas');
    const attributes: WebGLContextAttributes = {
      alpha: true,
      premultipliedAlpha: true,
      antialias: false,
      depth: false,
      stencil: false,
      preserveDrawingBuffer: true,
    };
    const gl = (canvas.getContext('webgl2', attributes) ??
      canvas.getContext('webgl', attributes) ??
      canvas.getContext('experimental-webgl', attributes)) as GL | null;
    if (!gl) return null;
    try {
      const panel = startProgram(gl, PANEL_VS, PANEL_FS);
      const blur = startProgram(gl, BLUR_VS, BLUR_FS);
      await finishPrograms(gl, [panel, blur]);
      return new GlassRenderer(canvas, gl, panel, blur);
    } catch {
      return null;
    }
  }

  private constructor(canvas: HTMLCanvasElement, gl: GL, panel: WebGLProgram, blur: WebGLProgram) {
    this.canvas = canvas;
    this.gl = gl;
    canvas.addEventListener('webglcontextlost', this.handleContextLost);
    this.panelProgram = panel;
    this.blurProgram = blur;
    const buffer = gl.createBuffer();
    if (!buffer) throw new Error('WebGL buffer allocation failed');
    this.quadBuffer = buffer;
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    this.panelAttrib = gl.getAttribLocation(this.panelProgram, 'a_pos');
    this.blurAttrib = gl.getAttribLocation(this.blurProgram, 'a_pos');
    const bg = gl.createTexture();
    if (!bg) throw new Error('WebGL texture allocation failed');
    this.bgTexture = bg;
    gl.bindTexture(gl.TEXTURE_2D, bg);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    const names = [
      'u_outCss',
      'u_bg',
      'u_blur',
      'u_viewport',
      'u_center',
      'u_localOffset',
      'u_size',
      'u_radius',
      'u_dpr',
      'u_tintColor',
      'u_accent',
      'u_tint',
      'u_brightness',
      'u_saturation',
      'u_blurMix',
      'u_refraction',
      'u_chroma',
      'u_lens',
      'u_highlight',
      'u_topHighlight',
      'u_shadowAlpha',
      'u_shadowSpread',
      'u_shadowInset',
      'u_shadowOffsetY',
      'u_shadowColor',
      'u_hover',
    ];
    this.panelUniforms = {};
    for (const name of names) {
      this.panelUniforms[name] = gl.getUniformLocation(this.panelProgram, name);
    }
    this.blurUniforms = {
      tex: gl.getUniformLocation(this.blurProgram, 'u_tex'),
      step: gl.getUniformLocation(this.blurProgram, 'u_step'),
    };
  }

  private createTexture(): WebGLTexture {
    const gl = this.gl;
    const texture = gl.createTexture();
    if (!texture) throw new Error('WebGL texture allocation failed');
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    return texture;
  }

  private ensureBlurTarget(target: BlurTarget, width: number, height: number): void {
    const gl = this.gl;
    if (!target.texture) target.texture = this.createTexture();
    if (target.width === width && target.height === height) return;
    gl.bindTexture(gl.TEXTURE_2D, target.texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    if (!target.framebuffer) target.framebuffer = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, target.framebuffer);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, target.texture, 0);
    if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
      throw new Error('Incomplete blur framebuffer');
    }
    target.width = width;
    target.height = height;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  private drawQuad(attrib: number): void {
    const gl = this.gl;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.quadBuffer);
    gl.enableVertexAttribArray(attrib);
    gl.vertexAttribPointer(attrib, 2, gl.FLOAT, false, 0, 0);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  private blurPass(destination: BlurTarget, source: WebGLTexture, stepX: number, stepY: number): void {
    const gl = this.gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, destination.framebuffer);
    gl.viewport(0, 0, destination.width, destination.height);
    gl.useProgram(this.blurProgram);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, source);
    gl.uniform1i(this.blurUniforms.tex, 0);
    gl.uniform2f(this.blurUniforms.step, stepX, stepY);
    this.drawQuad(this.blurAttrib);
  }

  setGround(ground: Ground): boolean {
    if (this.disposed) return false;
    const gl = this.gl;
    const width = Math.max(1, Math.ceil(ground.width));
    const height = Math.max(1, Math.ceil(ground.height));
    const blurWidth = Math.max(1, Math.ceil(width / BLUR_TEXEL_CSS));
    const blurHeight = Math.max(1, Math.ceil(height / BLUR_TEXEL_CSS));
    try {
      this.ensureBlurTarget(this.blurA, blurWidth, blurHeight);
      this.ensureBlurTarget(this.blurB, blurWidth, blurHeight);
    } catch {
      return false;
    }
    gl.disable(gl.BLEND);
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.CULL_FACE);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.bgTexture);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 0);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, ground.image);
    this.blurPass(this.blurA, this.bgTexture, 1 / blurWidth, 0);
    this.blurPass(this.blurB, this.blurA.texture!, 0, 1 / blurHeight);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    return true;
  }

  /** Waits for the work sent to the graphics card, because reading a panel sooner blocks the page. */
  async finished(): Promise<void> {
    const gl = this.gl;
    if (!('fenceSync' in gl)) return;
    const fence = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
    if (!fence) return;
    gl.flush();
    const deadline = performance.now() + 500;
    while (
      !this.disposed &&
      gl.clientWaitSync(fence, 0, 0) === gl.TIMEOUT_EXPIRED &&
      performance.now() < deadline
    ) {
      await new Promise((resolve) => window.setTimeout(resolve, 8));
    }
    gl.deleteSync(fence);
  }

  renderPanel(ctx: CanvasRenderingContext2D, params: PanelParams): void {
    if (this.disposed) return;
    const gl = this.gl;
    const pw = params.pixelWidth;
    const ph = params.pixelHeight;
    if (!pw || !ph) return;
    const glCanvas = this.canvas;
    if (glCanvas.width < pw || glCanvas.height < ph) {
      glCanvas.width = Math.max(glCanvas.width, pw);
      glCanvas.height = Math.max(glCanvas.height, ph);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, pw, ph);
    gl.disable(gl.BLEND);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(this.panelProgram);
    const u = this.panelUniforms;
    gl.uniform2f(u.u_outCss, pw / params.dpr, ph / params.dpr);
    gl.uniform2f(u.u_viewport, params.viewport[0], params.viewport[1]);
    gl.uniform2f(u.u_center, params.center[0], params.center[1]);
    gl.uniform2f(u.u_localOffset, params.localOffset[0], params.localOffset[1]);
    gl.uniform2f(u.u_size, params.size[0], params.size[1]);
    gl.uniform1f(u.u_radius, params.radius);
    gl.uniform1f(u.u_dpr, params.dpr);
    gl.uniform3f(u.u_tintColor, params.tintColor[0], params.tintColor[1], params.tintColor[2]);
    gl.uniform3f(u.u_accent, params.accent[0], params.accent[1], params.accent[2]);
    gl.uniform1f(u.u_tint, params.tint);
    gl.uniform1f(u.u_brightness, params.brightness);
    gl.uniform1f(u.u_saturation, params.saturation);
    gl.uniform1f(u.u_blurMix, params.blurMix);
    gl.uniform1f(u.u_refraction, params.refraction);
    gl.uniform1f(u.u_chroma, params.chroma);
    gl.uniform1f(u.u_lens, params.lens);
    gl.uniform1f(u.u_highlight, params.highlight);
    gl.uniform1f(u.u_topHighlight, params.topHighlight);
    gl.uniform1f(u.u_shadowAlpha, params.shadowAlpha);
    gl.uniform1f(u.u_shadowSpread, params.shadowSpread);
    gl.uniform1f(u.u_shadowInset, params.shadowInset);
    gl.uniform1f(u.u_shadowOffsetY, params.shadowOffsetY);
    gl.uniform3f(u.u_shadowColor, params.shadowColor[0], params.shadowColor[1], params.shadowColor[2]);
    gl.uniform1f(u.u_hover, params.hover);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.bgTexture);
    gl.uniform1i(u.u_bg, 0);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.blurB.texture);
    gl.uniform1i(u.u_blur, 1);
    this.drawQuad(this.panelAttrib);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, pw, ph);
    ctx.drawImage(glCanvas, 0, glCanvas.height - ph, pw, ph, 0, 0, pw, ph);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.canvas.removeEventListener('webglcontextlost', this.handleContextLost);
    this.gl.getExtension('WEBGL_lose_context')?.loseContext();
  }
}

/** What the ground looks like now, for the painter that has no page to read it from. */
function readGround(): GroundScene {
  const topography = document.querySelector<HTMLElement>('[data-topography]');
  const path = (weight: string) =>
    topography?.querySelector(`[data-topography-${weight}]`)?.getAttribute('d') ?? '';
  const dark = isDarkTheme();
  const opacity = topography
    ? Number.parseFloat(getComputedStyle(topography).getPropertyValue('--topography-opacity'))
    : NaN;
  return {
    width: Math.max(1, document.documentElement.clientWidth || window.innerWidth),
    height: Math.max(1, window.innerHeight),
    dpr: Math.max(1, window.devicePixelRatio || 1),
    dark,
    pageColor: getComputedStyle(document.body).backgroundColor,
    strokeColor:
      getComputedStyle(document.documentElement).getPropertyValue('--dim').trim() ||
      (dark ? '#a3adbc' : '#566173'),
    minor: path('minor'),
    major: path('major'),
    opacity: Number.isFinite(opacity) ? Math.min(1, Math.max(0, opacity)) : 0.42,
  };
}

interface GroundJob {
  scene: GroundScene;
  resolve: (ground: Ground | null) => void;
}

/** Paints in a worker, or on the page's own thread where a worker has no 2D canvas. */
class GroundPainter {
  private readonly worker: Worker | null = null;
  private readonly jobs = new Map<number, GroundJob>();
  private latest = 0;

  constructor() {
    if (typeof OffscreenCanvas === 'undefined') return;
    this.worker = new Worker(new URL('../lib/ground.worker.ts', import.meta.url), { type: 'module' });
    this.worker.addEventListener('message', ({ data }: MessageEvent<GroundReply>) => {
      this.finish(data.id, data.image);
    });
    this.worker.addEventListener('error', () => {
      for (const id of [...this.jobs.keys()]) this.finish(id);
    });
  }

  private finish(id: number, image?: ImageBitmap): void {
    const job = this.jobs.get(id);
    this.jobs.delete(id);
    job?.resolve(image ? { ...job.scene, image } : this.paintHere(job.scene));
  }

  private paintHere(scene: GroundScene): Ground | null {
    const image = paintGround(scene, (width, height) => {
      const canvas = document.createElement('canvas');
      canvas.width = width;
      canvas.height = height;
      return canvas;
    });
    return image && { ...scene, image };
  }

  /** The ground as the page has it now, or null when nothing can paint it. */
  paint(): Promise<Ground | null> {
    const scene = readGround();
    const { worker } = this;
    if (!worker) return Promise.resolve(this.paintHere(scene));
    this.latest += 1;
    const id = this.latest;
    return new Promise((resolve) => {
      this.jobs.set(id, { scene, resolve });
      worker.postMessage({ id, scene } satisfies GroundRequest);
    });
  }

  dispose(): void {
    this.worker?.terminate();
    for (const { resolve } of this.jobs.values()) resolve(null);
    this.jobs.clear();
  }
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

function configureSurface(spec: SurfaceSpec): SurfaceEntry | null {
  const root = document.querySelector<HTMLElement>(spec.rootSelector);
  if (!root) {
    if (spec.optional) return null;
    throw new Error(`Missing liquid glass root ${spec.rootSelector}`);
  }
  const elements = Array.from(root.querySelectorAll<HTMLElement>(`:scope > ${spec.glassSelector}`));
  if (!elements.length) {
    if (spec.optional) return null;
    throw new Error(`Missing liquid glass target ${spec.glassSelector}`);
  }
  const targets: GlassTarget[] = [];
  for (const element of elements) {
    const canvas = document.createElement('canvas');
    canvas.className = 'liquid-canvas';
    canvas.setAttribute('aria-hidden', 'true');
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('2D canvas is unavailable');
    element.prepend(canvas);
    const rect = element.getBoundingClientRect();
    targets.push({
      element,
      canvas,
      ctx,
      width: rect.width,
      height: rect.height,
      hovered: false,
    });
  }
  root.dataset.liquidRoot = spec.kind;
  return { spec, root, targets };
}

function cleanupSurfaces(entries: SurfaceEntry[]): void {
  for (const entry of entries) {
    delete entry.root.dataset.liquidRoot;
    for (const target of entry.targets) {
      target.canvas.remove();
    }
  }
}

function markEntranceReady(): void {
  document.documentElement.classList.add('has-entrance-ready');
}

let activeDispose: (() => void) | null = null;

async function boot(): Promise<void> {
  if (activeDispose) return;
  if (!supportsLiquidGlass() || prefersSolidGlass()) {
    markEntranceReady();
    return;
  }
  const controller = new AbortController();
  const signal = controller.signal;
  let disposed = false;
  let renderer: GlassRenderer | null = null;
  let painter: GroundPainter | null = null;
  let resizeObserver: ResizeObserver | null = null;
  let themeObserver: MutationObserver | null = null;
  let searchObserver: MutationObserver | null = null;
  let frame = 0;
  let scrollFrame = 0;
  let ground: Ground | null = null;
  let readyTimer = window.setTimeout(markEntranceReady, 1800);
  const settleEntranceGate = () => {
    if (readyTimer) {
      window.clearTimeout(readyTimer);
      readyTimer = 0;
    }
    markEntranceReady();
  };
  let darkTheme = isDarkTheme();
  let palette = readPalette();
  const dirty = new Set<GlassTarget>();
  const entries: SurfaceEntry[] = [];
  const targetByElement = new Map<HTMLElement, GlassTarget>();
  const entryByTarget = new Map<GlassTarget, SurfaceEntry>();

  const dispose = (markReady = true) => {
    if (disposed) return;
    disposed = true;
    controller.abort();
    if (frame) cancelAnimationFrame(frame);
    if (scrollFrame) cancelAnimationFrame(scrollFrame);
    resizeObserver?.disconnect();
    themeObserver?.disconnect();
    searchObserver?.disconnect();
    renderer?.dispose();
    painter?.dispose();
    if (readyTimer) {
      window.clearTimeout(readyTimer);
      readyTimer = 0;
    }
    cleanupSurfaces(entries);
    document.documentElement.classList.remove('has-liquid-glass');
    if (activeDispose === dispose) activeDispose = null;
    if (markReady) markEntranceReady();
  };
  activeDispose = dispose;
  document.addEventListener(
    'astro:before-swap',
    () => {
      document.documentElement.classList.remove('has-entrance-ready');
      dispose(false);
    },
    { once: true, signal },
  );

  const flush = () => {
    frame = 0;
    if (disposed || !renderer || !ground) return;
    const batch = Array.from(dirty);
    dirty.clear();
    for (const target of batch) {
      const entry = entryByTarget.get(target);
      if (entry) renderTarget(target, entry, false);
    }
  };

  const schedule = () => {
    if (disposed || frame) return;
    frame = requestAnimationFrame(flush);
  };

  const mark = (target: GlassTarget) => {
    if (disposed) return;
    dirty.add(target);
    schedule();
  };

  const markKind = (kind: SurfaceSpec['kind']) => {
    if (disposed) return;
    for (const entry of entries) {
      if (entry.spec.kind !== kind) continue;
      for (const target of entry.targets) dirty.add(target);
    }
    schedule();
  };

  let paints = 0;
  /** Takes the newest ground to the shader. False when nothing can paint it, or a newer one is on its way. */
  const loadGround = async (): Promise<boolean> => {
    paints += 1;
    const paint = paints;
    const next = (await painter?.paint()) ?? null;
    if (disposed || paint !== paints) {
      if (next?.image instanceof ImageBitmap) next.image.close();
      return false;
    }
    const loaded = next !== null && renderer !== null && renderer.setGround(next);
    if (next?.image instanceof ImageBitmap) next.image.close();
    if (!loaded) {
      dispose();
      return false;
    }
    await renderer?.finished();
    if (disposed || paint !== paints) return false;
    ground = next;
    darkTheme = next.dark;
    palette = readPalette();
    return true;
  };

  const markAll = () => {
    if (disposed) return;
    for (const entry of entries) {
      for (const target of entry.targets) dirty.add(target);
    }
    schedule();
  };

  let shown = false;
  const show = () => {
    shown = true;
    for (const entry of entries) {
      for (const target of entry.targets) renderTarget(target, entry, true);
    }
    document.documentElement.classList.add('has-liquid-glass');
    settleEntranceGate();
  };

  const markScene = () => {
    if (disposed) return;
    void loadGround().then((loaded) => {
      if (!loaded) return;
      if (shown) markAll();
      else show();
    });
  };

  function renderTarget(target: GlassTarget, entry: SurfaceEntry, force: boolean): void {
    if (!renderer || !ground) return;
    const element = target.element;
    if (!element.isConnected) return;
    const rect = element.getBoundingClientRect();
    const width = target.width;
    const height = target.height;
    if (width < 1 || height < 1) return;
    if (!force) {
      const viewportWidth = document.documentElement.clientWidth || window.innerWidth;
      const viewportHeight = window.innerHeight;
      if (rect.bottom <= 0 || rect.top >= viewportHeight || rect.right <= 0 || rect.left >= viewportWidth) return;
    }
    const look = getLook(entry.spec.kind, darkTheme);
    const style = getComputedStyle(element);
    const borderLeft = parseFloat(style.borderLeftWidth) || 0;
    const borderTop = parseFloat(style.borderTopWidth) || 0;
    // A card that is still rising is drawn for the place where it stops, so one drawing lasts.
    const moved = new DOMMatrix(style.transform === 'none' ? '' : style.transform);
    const padTop = SHADOW_PAD;
    const padBottom = entry.spec.kind === 'footer' ? 0 : SHADOW_PAD;
    const canvasCssWidth = width + SHADOW_PAD * 2;
    const canvasCssHeight = height + padTop + padBottom;
    const dpr = ground.dpr;
    const pixelWidth = Math.max(1, Math.round(canvasCssWidth * dpr));
    const pixelHeight = Math.max(1, Math.round(canvasCssHeight * dpr));
    const canvas = target.canvas;
    if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
      canvas.width = pixelWidth;
      canvas.height = pixelHeight;
    }
    canvas.style.left = `${-SHADOW_PAD - borderLeft}px`;
    canvas.style.top = `${-padTop - borderTop}px`;
    canvas.style.width = `${canvasCssWidth}px`;
    canvas.style.height = `${canvasCssHeight}px`;
    const hovered = target.hovered;
    const tint = hovered && look.hoverTint !== undefined ? look.hoverTint : look.tint;
    renderer.renderPanel(target.ctx, {
      pixelWidth,
      pixelHeight,
      viewport: [ground.width, ground.height],
      center: [rect.left - moved.m41 + rect.width / 2, rect.top - moved.m42 + rect.height / 2],
      localOffset: [0, (padTop - padBottom) / 2],
      size: [width, height],
      radius: look.radius,
      dpr,
      tintColor: palette.tint,
      accent: palette.accent,
      tint,
      brightness: look.brightness,
      saturation: look.saturation,
      blurMix: look.blurMix,
      refraction: look.refraction,
      chroma: look.chroma,
      lens: look.lens,
      highlight: look.highlight,
      topHighlight: look.topHighlight === false ? 0 : 1,
      shadowAlpha: look.shadowAlpha,
      shadowSpread: look.shadowSpread,
      shadowInset: look.shadowInset,
      shadowOffsetY: look.shadowOffsetY,
      shadowColor: palette.shadow,
      hover: look.accentRing && hovered ? 1 : 0,
    });
  }

  try {
    // Both take a while and block nothing, so they start before the contours are there.
    painter = new GroundPainter();
    const creating = GlassRenderer.create();
    await waitForTopography(signal);
    if (signal.aborted) {
      void creating.then((created) => created?.dispose());
      return;
    }

    for (const spec of SURFACES) {
      const entry = configureSurface(spec);
      if (!entry) continue;
      entries.push(entry);
      for (const target of entry.targets) {
        targetByElement.set(target.element, target);
        entryByTarget.set(target, entry);
      }
    }
    if (!entries.length) {
      dispose();
      return;
    }

    const created = await creating;
    if (signal.aborted) {
      created?.dispose();
      return;
    }
    renderer = created;
    if (!renderer) {
      dispose();
      return;
    }
    renderer.onContextLost = dispose;

    resizeObserver = new ResizeObserver((observed) => {
      if (disposed) return;
      for (const record of observed) {
        const element = record.target as HTMLElement;
        const target = targetByElement.get(element);
        if (!target) continue;
        const box = record.borderBoxSize?.[0];
        const nextWidth = box ? box.inlineSize : record.contentRect.width;
        const nextHeight = box ? box.blockSize : record.contentRect.height;
        if (Math.abs(target.width - nextWidth) < 0.25 && Math.abs(target.height - nextHeight) < 0.25) continue;
        target.width = nextWidth;
        target.height = nextHeight;
        mark(target);
      }
    });

    for (const entry of entries) {
      for (const target of entry.targets) {
        resizeObserver.observe(target.element);
        if (entry.spec.kind === 'cards') {
          const update = (hovered: boolean) => {
            if (disposed || target.hovered === hovered) return;
            target.hovered = hovered;
            mark(target);
          };
          target.element.addEventListener(
            'pointerenter',
            (event) => {
              if (event.pointerType === 'touch') return;
              update(true);
            },
            { signal },
          );
          target.element.addEventListener('pointerleave', () => update(false), { signal });
          target.element.addEventListener('pointercancel', () => update(false), { signal });
        }
      }
    }

    window.addEventListener(
      'scroll',
      () => {
        if (disposed || scrollFrame) return;
        scrollFrame = requestAnimationFrame(() => {
          scrollFrame = 0;
          if (disposed) return;
          markKind('header');
          markKind('cards');
          markKind('footer');
        });
      },
      { passive: true, signal },
    );
    window.addEventListener(
      'resize',
      () => {
        if (!disposed) markScene();
      },
      { passive: true, signal },
    );
    // Fonts can move the panels, and change nothing in the ground under them.
    document.fonts?.ready.then(markAll);
    themeObserver = new MutationObserver(() => {
      if (disposed) return;
      if (isDarkTheme() !== darkTheme) markScene();
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });

    const searchDialog = document.querySelector<HTMLDialogElement>('.search-dialog');
    if (searchDialog) {
      const syncSearch = () => {
        if (disposed) return;
        const target = targetByElement.get(searchDialog);
        if (target) mark(target);
      };
      searchObserver = new MutationObserver(syncSearch);
      searchObserver.observe(searchDialog, { attributes: true, attributeFilter: ['open'] });
      searchDialog.addEventListener(
        'animationend',
        (event) => {
          if (event.target === searchDialog) syncSearch();
        },
        { signal },
      );
    }

    document.documentElement.classList.remove('has-liquid-glass');
    markScene();
  } catch {
    dispose();
    return;
  }

  const media = [
    window.matchMedia('(prefers-reduced-transparency: reduce)'),
    window.matchMedia('(prefers-contrast: more)'),
    window.matchMedia('(forced-colors: active)'),
  ];
  for (const query of media) {
    query.addEventListener(
      'change',
      () => {
        dispose(false);
        void boot();
      },
      { signal },
    );
  }
}

document.addEventListener('astro:before-swap', () => {
  document.documentElement.classList.remove('has-entrance-ready');
});
document.addEventListener('astro:after-swap', () => void boot());
document.addEventListener('astro:page-load', () => void boot());
if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', () => void boot(), { once: true });
} else {
  void boot();
}
