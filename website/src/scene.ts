// The opening shot, in one WebGL2 pass and no library.
//
// A still is shown the way a decoder delivers it: coarse macroblocks first, then finer ones.
// Scrolling moves the camera into the brightest part of the frame until single pixels, and
// then the red, green and blue stripes of each pixel, fill the screen. The pointer is a loupe
// with the same optics. Grain changes 24 times a second, like film.

const vertex = /* glsl */ `#version 300 es
in vec2 corner;
out vec2 uv;
void main() {
  uv = corner * .5 + .5;
  gl_Position = vec4(corner, 0., 1.);
}`;

const fragment = /* glsl */ `#version 300 es
precision highp float;
uniform sampler2D before, after;
uniform vec2 size, texels, focus, mouse;
uniform float zoom, decode, loupe, frame, dim, ratio;
in vec2 uv;
out vec4 color;

float hash(vec2 p) {
  vec3 q = fract(vec3(p.xyx) * vec3(.1031, .1030, .0973));
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

// A block of the next still at the level of detail the decoder has reached,
// or the previous still where the block has not arrived yet.
vec3 still(vec2 p, bool nearest) {
  vec2 t = clamp(p, 0., 1.) * texels;
  vec3 next = nearest ? texelFetch(after, ivec2(min(t, texels - 1.)), 0).rgb : texture(after, p).rgb;
  if (decode >= 1.) return next;
  float arrive = clamp(decode / .38, 0., 1.);
  float level = floor(clamp((decode - .38) / .62, 0., 1.) * 6.);
  float block = exp2(6. - level);
  vec2 cell = floor(t / block);
  vec3 coarse = textureLod(after, (cell + .5) * block / texels, 6. - level).rgb;
  vec3 prev = nearest ? texelFetch(before, ivec2(min(t, texels - 1.)), 0).rgb : texture(before, p).rgb;
  float shown = step(hash(floor(t / 64.)), arrive);
  return mix(prev, level >= 6. ? next : coarse, shown);
}

void main() {
  vec2 px = uv * size;
  float aspect = size.x / size.y, image = texels.x / texels.y;
  vec2 cover = aspect > image ? vec2(1., image / aspect) : vec2(aspect / image, 1.);
  vec2 screen = (uv - .5) * cover + .5;

  // The camera keeps the bright point where it was, then centres it as it closes in.
  float e = zoom * zoom * (3. - 2. * zoom);
  float base = size.y / (texels.y * cover.y);  // device pixels per texel at rest
  float scale = exp(log(max(1., 27. * ratio / base)) * pow(e, 1.1));
  vec2 anchor = mix(focus, vec2(.5), smoothstep(.1, .9, e));
  vec2 p = focus + (screen - anchor) / scale;

  // The loupe: strongest in the middle, bending at the rim.
  vec2 m = (mouse - .5) * cover + .5;
  vec2 mp = focus + (m - anchor) / scale;
  float radius = .17;
  vec2 offset = (uv - mouse) * vec2(aspect, 1.);
  float d = length(offset) / radius;
  float inside = 1. - smoothstep(.96, 1., d);
  float power = 1. + 23. * loupe * (1. - smoothstep(0., .3, e)) * inside * (1. - .12 * d * d);
  p = mp + (p - mp) / power;
  float density = base * scale * power;  // device pixels per texel here

  vec2 t = p * texels;
  vec3 smooth_ = still(p, false);
  vec3 block = still((floor(t) + .5) / texels, true);

  // Pixel blocks with a hairline gap, then the three stripes of an LCD pixel.
  vec2 cell = fract(t);
  float aa = 1.5 / density;
  float gap = .06;
  float boxY = smoothstep(gap, gap + aa, cell.y) * smoothstep(gap, gap + aa, 1. - cell.y);
  float boxX = smoothstep(gap, gap + aa, cell.x) * smoothstep(gap, gap + aa, 1. - cell.x);
  float s = cell.x * 3.;
  float k = floor(s), f = fract(s);
  float a3 = aa * 3.;
  float stripe = smoothstep(.16, .16 + a3, f) * smoothstep(.16, .16 + a3, 1. - f) * boxY;
  vec3 channel = vec3(k == 0., k == 1., k == 2.);
  float gx = (f - .5) * 2.2, gy = (cell.y - .5) * 2.;
  float glow = exp(-gx * gx * 2.) * exp(-gy * gy * 1.5);
  vec3 lit = block * channel * (stripe * 2.4 + glow * .22);

  float pixels = smoothstep(2.5, 5.5, density);
  float stripes = smoothstep(9., 21., density);
  vec3 c = mix(smooth_, block * boxX * boxY, pixels);
  c = mix(c, lit, stripes);

  // Highlights bleed light as they would on an HDR panel, until single pixels take over.
  vec3 bloom = textureLod(after, p, 4.5).rgb;
  float peak = max(max(bloom.r, bloom.g), bloom.b);
  c += bloom * smoothstep(.6, 1., peak) * (.05 + .3 * e) * (1. - pixels) * decode;

  // The loupe's rim.
  float rim = smoothstep(.95, .985, d) * (1. - smoothstep(.985, 1.02, d));
  c = mix(c, vec3(1.), rim * .55 * loupe * (1. - smoothstep(0., .3, e)));

  // Vignette, grain at 24 frames a second, then the lights go down.
  vec2 v = uv - .5;
  c *= 1. - dot(v, v) * .55 * (1. - e);
  c += (hash(floor(px) + frame * 17.) - .5) * .05;
  c *= 1. - dim;
  color = vec4(max(c, 0.), 1.);
}`;

export type ShotState = {
  zoom: number;
  decode: number;
  frame: number;
  dim: number;
  loupe: number;
  mouse: [number, number];
  focus: [number, number];
};

function compile(gl: WebGL2RenderingContext, type: number, source: string) {
  const shader = gl.createShader(type)!;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader) || "shader");
  return shader;
}

/** A bright edge in a still, in texture coordinates: where light meets shadow, single
 *  pixels still show the picture when the camera is close. */
export function brightest(image: HTMLImageElement): [number, number] {
  const w = 240,
    h = Math.max(8, Math.round((240 * image.naturalHeight) / image.naturalWidth));
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
  ctx.drawImage(image, 0, 0, w, h);
  const { data } = ctx.getImageData(0, 0, w, h);
  const l = (x: number, y: number) => {
    const i = (y * w + x) * 4;
    return (0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2]) / 255;
  };
  const chroma = (x: number, y: number) => {
    const i = (y * w + x) * 4;
    return (Math.max(data[i], data[i + 1], data[i + 2]) - Math.min(data[i], data[i + 1], data[i + 2])) / 255;
  };
  let best = -1,
    at: [number, number] = [0.5, 0.5];
  for (let y = 3; y < h - 3; y++)
    for (let x = 6; x < w - 6; x++) {
      const edge = Math.hypot(l(x + 1, y) - l(x - 1, y), l(x, y + 1) - l(x, y - 1));
      // Colour against shadow, near the middle of the frame: narrow screens crop the sides.
      let colour = 0;
      for (let j = -2; j <= 2; j++) for (let i = -2; i <= 2; i++) colour += chroma(x + i, y + j);
      const score = edge * (0.15 + colour / 25) * (0.35 + l(x, y)) * (1 - 0.9 * Math.abs(x / w - 0.5));
      if (score > best) {
        best = score;
        at = [(x + 0.5) / w, 1 - (y + 0.5) / h];
      }
    }
  return at;
}

export function createShot(gl: WebGL2RenderingContext) {
  const canvas = gl.canvas as HTMLCanvasElement;
  const program = gl.createProgram()!;
  gl.attachShader(program, compile(gl, gl.VERTEX_SHADER, vertex));
  gl.attachShader(program, compile(gl, gl.FRAGMENT_SHADER, fragment));
  gl.bindAttribLocation(program, 0, "corner");
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program) || "link");
  gl.useProgram(program);
  const buffer = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  const u = (name: string) => gl.getUniformLocation(program, name);
  const uniforms = {
    size: u("size"),
    texels: u("texels"),
    focus: u("focus"),
    mouse: u("mouse"),
    zoom: u("zoom"),
    decode: u("decode"),
    loupe: u("loupe"),
    frame: u("frame"),
    dim: u("dim"),
    ratio: u("ratio"),
  };
  gl.uniform1i(u("before"), 0);
  gl.uniform1i(u("after"), 1);

  function texture(unit: number) {
    const t = gl.createTexture()!;
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    // A black pixel until the first still arrives, so the first decode starts from darkness.
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([0, 0, 0, 255]));
    return t;
  }
  // Two slots that swap roles: the one shown last becomes "before".
  const slots = [texture(0), texture(1)];
  let current = 1;
  let dims: [number, number] = [1, 1];

  return {
    /** Upload the next still. Decoding from the previous one starts at `decode = 0`. */
    show(image: HTMLImageElement) {
      current = 1 - current;
      gl.activeTexture(gl.TEXTURE0 + 1);
      gl.bindTexture(gl.TEXTURE_2D, slots[current]);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, slots[1 - current]);
      dims = [image.naturalWidth, image.naturalHeight];
    },
    draw(s: ShotState) {
      const ratio = Math.min(1.5, devicePixelRatio);
      const w = Math.round(canvas.clientWidth * ratio),
        h = Math.round(canvas.clientHeight * ratio);
      if (!w || !h) return;
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      gl.viewport(0, 0, w, h);
      gl.uniform2f(uniforms.size, w, h);
      gl.uniform2f(uniforms.texels, dims[0], dims[1]);
      gl.uniform2f(uniforms.focus, s.focus[0], s.focus[1]);
      gl.uniform2f(uniforms.mouse, s.mouse[0], s.mouse[1]);
      gl.uniform1f(uniforms.zoom, s.zoom);
      gl.uniform1f(uniforms.decode, s.decode);
      gl.uniform1f(uniforms.loupe, s.loupe);
      gl.uniform1f(uniforms.frame, s.frame);
      gl.uniform1f(uniforms.dim, s.dim);
      gl.uniform1f(uniforms.ratio, ratio);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },
  };
}
