// The two sound illustrations, drawn as light in WebGL2: night mode's waveform and the
// surround field behind speech boost. Each is one fragment shader over the canvas, running
// only while on screen. Reduced motion shows a single still frame. Without WebGL2 the caller
// falls back to the 2D drawings.

const VERTEX = `#version 300 es
void main() {
  vec2 p = vec2(gl_VertexID == 1 ? 3. : -1., gl_VertexID == 2 ? 3. : -1.);
  gl_Position = vec4(p, 0., 1.);
}`;

const HEADER = `#version 300 es
precision highp float;
uniform vec2 res;     // CSS pixels
uniform float ratio;  // device pixels per CSS pixel
uniform float time;   // seconds
uniform float value;  // the switch, eased from 0 to 1
out vec4 color;
const float PI = 3.14159265;
`;

// A whisper on the left, music on the right. Night mode lifts one and lowers the other
// until both sit at a similar level. Each strand is the same sound a moment apart.
const NIGHT = `${HEADER}
float envelope(float t) {
  float a = (t - .25) * 6., b = (t - .76) * 6.7;
  float whisper = exp(-a * a) * (.23 + .42 * value);
  float music = exp(-b * b) * (1. - .34 * value);
  return whisper + music;
}
void main() {
  vec2 p = vec2(gl_FragCoord.x, res.y * ratio - gl_FragCoord.y) / ratio;
  float t = p.x / res.x;
  float mid = res.y * .5;
  float breathe = .86 + .14 * sin(time * 1.9 + t * 11.);
  float amp = envelope(t) * breathe * res.y * .43;
  float light = 0.;
  const int STRANDS = 30;
  for (int i = 0; i < STRANDS; i++) {
    float z = float(i) / float(STRANDS);
    float a = t * 24. + z * 4. - time * 1.4;
    float b = t * 48. - z * 7. + time * 2.3;
    float c = t * 16. + z * 3. + time * .8;
    float wave = .7 * sin(a) + .25 * cos(b) + .17 * sin(c);
    // The slope per pixel, so steep strands stay as thin as flat ones.
    float slope = amp * (.7 * 24. * cos(a) - .25 * 48. * sin(b) + .17 * 16. * cos(c)) / res.x;
    float d = abs(p.y - mid - amp * wave) / sqrt(1. + slope * slope);
    light += (.06 + .24 * z) * ((1. - smoothstep(0., 1.1, d)) + .18 * exp(-d * d / 10.));
  }
  // Level meters every four pixels, bouncing with the sound.
  float column = floor(p.x / 4.);
  float bar = step(fract(p.x / 4.), .24);
  float level = (t < .5 ? .15 + value * .36 : 1. - value * .38) * sin(t * PI) * sin(t * PI);
  float bounce = .55 + .45 * abs(sin(column * 1.7 + time * 7.3)) * (.5 + .5 * sin(column * .31 - time * 2.));
  float size = (.5 + .45 * cos(column * 18.3)) * level * bounce * res.y * .27;
  light += .6 * bar * step(abs(p.y - mid), size + .5);
  // Light fades towards the edges of the page.
  float edge = mix(.55, 1., smoothstep(0., .28, t) * (1. - smoothstep(.72, 1., t)));
  color = vec4(vec3(min(light, 1.) * edge), 1.);
}`;

// The listener in the middle; C ahead, L and R either side, Ls and Rs behind. Each ring of
// dots is the sound field a moment earlier, so the shape moves outwards. Speech boost
// raises the centre, where dialogue is, and lowers the surround.
const SPEECH = `${HEADER}
float lobe(float angle, float at, float width) {
  float d = mod(angle - at + PI, 2. * PI) - PI;
  return exp(-d * d / (width * width));
}
float field(float angle, float when) {
  // Dialogue arrives in syllables; the music around it swells slowly.
  float voice = .45 + .55 * pow(abs(sin(when * 5.3) * sin(when * 2.1 + 1.)), .6);
  float music = .75 + .25 * sin(when * 1.3 + angle * 2.);
  float centre = mix(.85, 1.6, value) * voice;
  float front = mix(.8, .62, value) * music;
  float back = mix(.8, .4, value) * (.75 + .25 * sin(when * .9 + 2.));
  // Pointed at the labels around the dial (49° and 131°), not at the ITU angles.
  return centre * lobe(angle, 0., .42)
    + front * (lobe(angle, -.85, .45) + lobe(angle, .85, .45))
    + back * (lobe(angle, -2.29, .5) + lobe(angle, 2.29, .5));
}
void main() {
  vec2 p = vec2(gl_FragCoord.x, res.y * ratio - gl_FragCoord.y) / ratio - res * .5;
  float r = res.x * .4;
  float rho = length(p);
  float angle = atan(p.x, -p.y); // 0 straight up, clockwise
  float light = 0.;
  // Guide rings and the dial.
  for (int i = 1; i <= 5; i++) light += .13 * (1. - smoothstep(0., 1., abs(rho - float(i) * r * .2)));
  float tick = fract(angle / (2. * PI) * 144. + .5) - .5;
  float major = step(abs(fract(angle / (2. * PI) * 12. + .5) - .5), .5 / 12.);
  float arc = abs(tick) * 2. * PI / 144. * rho;
  float dial = rho - r * 1.14;
  float clear = step(.07, abs(angle)); // the C label sits at the top of the dial
  light += clear * mix(.33, 1., major) * (1. - smoothstep(.4, 1., arc)) * step(0., dial) * step(dial, mix(4., 12., major));
  // The field, one ring of dots per moment.
  const int RINGS = 22;
  const float DOTS = 150.;
  float cell = fract(angle / (2. * PI) * DOTS + .5) - .5;
  float along = cell * 2. * PI / DOTS * rho;
  for (int k = 0; k < RINGS; k++) {
    float z = float(k) / float(RINGS - 1);
    // Outer rings are older: the sound spreads out from the listener and turns slightly.
    float when = time - z * 1.6;
    float turn = angle - .12 * sin(z * 3. + time * .4);
    float wobble = .05 * sin(turn * 5. + z * 6. + time * .7);
    float radius = r * (.14 + (.22 + .62 * z) * (field(turn, when) * .78 + wobble));
    float d = length(vec2(along, rho - radius));
    light += (1. - .6 * z) * .8 * (1. - smoothstep(.2, 1.25, d));
  }
  light += 1. - smoothstep(3.5, 4.5, rho);
  color = vec4(vec3(min(light, 1.)), 1.);
}`;

function compile(gl: WebGL2RenderingContext, fragment: string) {
  const program = gl.createProgram()!;
  for (const [type, source] of [
    [gl.VERTEX_SHADER, VERTEX],
    [gl.FRAGMENT_SHADER, fragment],
  ] as const) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  return program;
}

/** Returns a setter for the switch's state, or null when the canvas cannot run WebGL2. */
function lightCanvas(canvas: HTMLCanvasElement, fragment: string, reduced: MediaQueryList) {
  const gl = canvas.getContext("webgl2", {
    antialias: false,
    alpha: false,
    powerPreference: "low-power",
    failIfMajorPerformanceCaveat: true,
  });
  if (!gl) return null;
  // Once a canvas has given out a WebGL context it cannot draw in 2D: hand the fallback a fresh one.
  const fallback = () => {
    gl.getExtension("WEBGL_lose_context")?.loseContext();
    canvas.replaceWith(canvas.cloneNode());
    return null;
  };
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  // Per-pixel loops on every frame are too much for a software renderer.
  if (info && /swiftshader|llvmpipe|softpipe|software|basic render driver/i.test(gl.getParameter(info.UNMASKED_RENDERER_WEBGL)))
    return fallback();
  let res: WebGLUniformLocation | null, ratio: typeof res, time: typeof res, value: typeof res;
  function setup() {
    const program = compile(gl!, fragment);
    if (!program) return false;
    gl!.useProgram(program);
    [res, ratio, time, value] = ["res", "ratio", "time", "value"].map((n) => gl!.getUniformLocation(program, n));
    return true;
  }
  if (!setup()) return fallback();
  let visible = false,
    id = 0,
    current = 1,
    goal = 1,
    last = 0,
    clock = 4; // seconds of animation shown so far; the still frame for reduced motion
  function draw(now: number) {
    id = 0;
    const w = canvas.clientWidth,
      h = canvas.clientHeight;
    if (!w || !h || gl!.isContextLost()) return;
    const moving = !reduced.matches;
    const step = last && moving ? Math.min(0.05, (now - last) / 1000) : 0;
    last = moving ? now : 0;
    clock += step;
    current = moving ? goal + (current - goal) * Math.exp(-step * 5) : goal;
    if (Math.abs(current - goal) < 0.002) current = goal;
    // Shaders cost per pixel: stay under about 1.5 million pixels.
    const scale = Math.min(devicePixelRatio, 2, Math.sqrt(1.5e6 / (w * h)));
    if (canvas.width !== Math.round(w * scale) || canvas.height !== Math.round(h * scale)) {
      canvas.width = Math.round(w * scale);
      canvas.height = Math.round(h * scale);
    }
    gl!.viewport(0, 0, canvas.width, canvas.height);
    gl!.uniform2f(res, w, h);
    gl!.uniform1f(ratio, canvas.width / w);
    gl!.uniform1f(time, clock);
    gl!.uniform1f(value, current);
    gl!.drawArrays(gl!.TRIANGLES, 0, 3);
    if (visible && !document.hidden && moving) id = requestAnimationFrame(draw);
  }
  function kick() {
    if (!id && visible && !document.hidden) {
      last = 0;
      id = requestAnimationFrame(draw);
    }
  }
  new IntersectionObserver(([e]) => {
    visible = e.isIntersecting;
    kick();
  }).observe(canvas);
  new ResizeObserver(kick).observe(canvas);
  document.addEventListener("visibilitychange", kick);
  reduced.addEventListener("change", kick);
  canvas.addEventListener("webglcontextlost", (e) => e.preventDefault());
  canvas.addEventListener("webglcontextrestored", () => setup() && kick());
  return (to: number) => {
    goal = to;
    kick();
  };
}

export const nightLight = (canvas: HTMLCanvasElement, reduced: MediaQueryList) =>
  lightCanvas(canvas, NIGHT, reduced);
export const speechLight = (canvas: HTMLCanvasElement, reduced: MediaQueryList) =>
  lightCanvas(canvas, SPEECH, reduced);
