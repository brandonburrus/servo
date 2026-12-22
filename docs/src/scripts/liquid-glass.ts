interface SurfaceSpec {
  kind: 'header' | 'footer' | 'cards' | 'install' | 'search';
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

type GL = WebGLRenderingContext | WebGL2RenderingContext;

const TOPOGRAPHY_WIDTH = 1440;
const TOPOGRAPHY_HEIGHT = 900;
const GRAIN_SIZE = 180;
const SHADOW_PAD = 32;
const BLUR_TEXEL_CSS = 3;

const SURFACES: SurfaceSpec[] = [
  { kind: 'header', rootSelector: '.liquid-root--header', glassSelector: '.site-header', optional: true },
  { kind: 'footer', rootSelector: '.liquid-root--footer', glassSelector: '.site-footer', optional: true },
  { kind: 'cards', rootSelector: '.liquid-root--cards', glassSelector: '.area-card', optional: true },
  { kind: 'install', rootSelector: '.liquid-root--install', glassSelector: '.install-bar', optional: true },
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
  install: {
    light: {
      tint: 0.36,
      brightness: -0.01,
      saturation: 1.06,
      blurMix: 0.45,
      refraction: 11,
      chroma: 1,
      lens: 14,
      radius: 14,
      highlight: 0.42,
      shadowAlpha: 0.12,
      shadowSpread: 26,
      shadowInset: 18,
      shadowOffsetY: 10,
    },
    dark: {
      tint: 0.6,
      brightness: 0.035,
      saturation: 1.06,
      blurMix: 0.45,
      refraction: 11,
      chroma: 1,
      lens: 14,
      radius: 14,
      highlight: 0.11,
      shadowAlpha: 0.12,
      shadowSpread: 26,
      shadowInset: 18,
      shadowOffsetY: 10,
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
  if (typeof Path2D === 'undefined' || typeof DOMMatrix === 'undefined' || typeof ResizeObserver === 'undefined') {
    return false;
  }
  const probe = document.createElement('canvas');
  const gl = probe.getContext('webgl2') ?? probe.getContext('webgl');
  if (!gl) return false;
  const lose = gl.getExtension('WEBGL_lose_context');
  lose?.loseContext();
  return true;
}

function getLook(kind: SurfaceSpec['kind'], dark: boolean): GlassLook {
  return LOOKS[kind][dark ? 'dark' : 'light'];
}

function compileShader(gl: GL, type: number, source: string): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) throw new Error('WebGL shader allocation failed');
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? 'unknown shader error';
    gl.deleteShader(shader);
    throw new Error(log);
  }
  return shader;
}

function createProgram(gl: GL, vertexSource: string, fragmentSource: string): WebGLProgram {
  const vertex = compileShader(gl, gl.VERTEX_SHADER, vertexSource);
  const fragment = compileShader(gl, gl.FRAGMENT_SHADER, fragmentSource);
  const program = gl.createProgram();
  if (!program) throw new Error('WebGL program allocation failed');
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragment);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(program) ?? 'unknown link error';
    gl.deleteProgram(program);
    throw new Error(log);
  }
  return program;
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

  static create(): GlassRenderer | null {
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
      return new GlassRenderer(canvas, gl);
    } catch {
      return null;
    }
  }

  private constructor(canvas: HTMLCanvasElement, gl: GL) {
    this.canvas = canvas;
    this.gl = gl;
    canvas.addEventListener('webglcontextlost', this.handleContextLost);
    this.panelProgram = createProgram(gl, PANEL_VS, PANEL_FS);
    this.blurProgram = createProgram(gl, BLUR_VS, BLUR_FS);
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

  setGround(ground: HTMLCanvasElement, viewportWidth: number, viewportHeight: number): boolean {
    if (this.disposed) return false;
    const gl = this.gl;
    const width = Math.max(1, Math.ceil(viewportWidth));
    const height = Math.max(1, Math.ceil(viewportHeight));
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
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, ground);
    this.blurPass(this.blurA, this.bgTexture, 1 / blurWidth, 0);
    this.blurPass(this.blurB, this.blurA.texture!, 0, 1 / blurHeight);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    return true;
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

class GroundPainter {
  readonly scene: HTMLCanvasElement;
  width = 0;
  height = 0;
  dpr = 1;
  ready: boolean;
  private readonly sceneCtx: CanvasRenderingContext2D | null;
  private readonly topo: HTMLCanvasElement;
  private readonly topoCtx: CanvasRenderingContext2D | null;
  private grainTile: HTMLCanvasElement | null = null;

  constructor() {
    this.scene = document.createElement('canvas');
    this.sceneCtx = this.scene.getContext('2d');
    this.topo = document.createElement('canvas');
    this.topoCtx = this.topo.getContext('2d');
    this.ready = Boolean(this.sceneCtx && this.topoCtx);
  }

  renderScene(): boolean {
    if (!this.sceneCtx || !this.topoCtx) return false;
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
    const dark = isDarkTheme();
    const scene = this.sceneCtx;
    scene.setTransform(1, 0, 0, 1, 0, 0);
    scene.globalAlpha = 1;
    scene.globalCompositeOperation = 'source-over';
    scene.clearRect(0, 0, pixelWidth, pixelHeight);
    scene.fillStyle = pageColor;
    scene.fillRect(0, 0, pixelWidth, pixelHeight);

    const grain = scene.createPattern(this.createGrainTile(), 'repeat');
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
    return true;
  }

  private createGrainTile(): HTMLCanvasElement {
    if (this.grainTile) return this.grainTile;
    const tile = document.createElement('canvas');
    tile.width = GRAIN_SIZE;
    tile.height = GRAIN_SIZE;
    const tileContext = tile.getContext('2d');
    if (tileContext) {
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
    }
    this.grainTile = tile;
    return tile;
  }

  dispose(): void {
    this.scene.width = 0;
    this.scene.height = 0;
    this.topo.width = 0;
    this.topo.height = 0;
    this.grainTile = null;
  }
}

function waitForPromise(promise: Promise<unknown>, timeoutMs: number, signal: AbortSignal): Promise<void> {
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
  let entranceFrame = 0;
  let readyTimer = window.setTimeout(markEntranceReady, 1800);
  const settleEntranceGate = () => {
    if (readyTimer) {
      window.clearTimeout(readyTimer);
      readyTimer = 0;
    }
    markEntranceReady();
  };
  let sceneDirty = false;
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
    if (entranceFrame) cancelAnimationFrame(entranceFrame);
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
    if (disposed || !renderer || !painter) return;
    if (sceneDirty) {
      if (!painter.renderScene()) {
        dispose();
        return;
      }
      if (!renderer.setGround(painter.scene, painter.width, painter.height)) {
        dispose();
        return;
      }
      sceneDirty = false;
      for (const entry of entries) {
        for (const target of entry.targets) dirty.add(target);
      }
    }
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

  const markScene = () => {
    if (disposed) return;
    sceneDirty = true;
    schedule();
  };

  const watchEntrance = () => {
    if (!document.body.classList.contains('has-landing-entrance')) return;
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    if (typeof document.getAnimations !== 'function') return;
    const nodes = document.querySelectorAll<HTMLElement>(
      '.landing-actions, .landing-areas .area-card',
    );
    const animations = Array.from(nodes).flatMap((node) =>
      node.getAnimations().filter((animation) => {
        const name = (animation as Animation & { animationName?: string }).animationName;
        return name === 'reveal-fade' || name === 'sheet-rise';
      }),
    );
    if (!animations.length) return;
    let settled = false;
    const tick = () => {
      entranceFrame = 0;
      if (disposed || settled) return;
      markKind('cards');
      markKind('install');
      entranceFrame = requestAnimationFrame(tick);
    };
    entranceFrame = requestAnimationFrame(tick);
    void Promise.all(
      animations.map((animation) => animation.finished.catch(() => undefined)),
    ).then(() => {
      settled = true;
      if (entranceFrame) {
        cancelAnimationFrame(entranceFrame);
        entranceFrame = 0;
      }
      markKind('cards');
      markKind('install');
    });
  };

  function renderTarget(target: GlassTarget, entry: SurfaceEntry, force: boolean): void {
    if (!renderer || !painter) return;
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
    const padTop = SHADOW_PAD;
    const padBottom = entry.spec.kind === 'footer' ? 0 : SHADOW_PAD;
    const canvasCssWidth = width + SHADOW_PAD * 2;
    const canvasCssHeight = height + padTop + padBottom;
    const dpr = painter.dpr;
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
      viewport: [painter.width, painter.height],
      center: [rect.left + rect.width / 2, rect.top + rect.height / 2],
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
    await waitForTopography(signal);
    if (signal.aborted) return;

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

    painter = new GroundPainter();
    if (!painter.ready) {
      dispose();
      return;
    }
    renderer = GlassRenderer.create();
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
          markKind('install');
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
    document.fonts?.ready.then(() => {
      if (!disposed) markScene();
    });
    window.addEventListener(
      'load',
      () => {
        if (!disposed) markScene();
      },
      { once: true, signal },
    );

    themeObserver = new MutationObserver(() => {
      if (disposed) return;
      const next = isDarkTheme();
      if (next === darkTheme) return;
      darkTheme = next;
      palette = readPalette();
      markScene();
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

    darkTheme = isDarkTheme();
    palette = readPalette();
    document.documentElement.classList.remove('has-liquid-glass');
    if (!painter.renderScene()) {
      dispose();
      return;
    }
    if (!renderer.setGround(painter.scene, painter.width, painter.height)) {
      dispose();
      return;
    }
    sceneDirty = false;
    for (const entry of entries) {
      for (const target of entry.targets) renderTarget(target, entry, true);
    }
    document.documentElement.classList.add('has-liquid-glass');
    settleEntranceGate();
    watchEntrance();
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
