// The first time Terminals opens, a star falls in on itself and bursts, and the
// page appears behind its light. Decoration only: whatever goes wrong here, the
// page is there without it.

import { prefersMotion } from "./motion";
import "./supernova.css";

export interface Supernova {
  /** Play it from the next frame of the screen on. Waits until it is ready. */
  start(): void;
  /** Resolves when nothing of it is left on the page. */
  done: Promise<void>;
  /** Fade out now. */
  end(): void;
}

/** Seconds. The burst itself is `BURST` in the shader. */
const LENGTH = 1.2;
/** The moment with the most to draw. */
const HEAVIEST = .55;
/** Milliseconds one drawing may take before the picture gets coarser, and before there is none. */
const SLOW = 14, TOO_SLOW = 40;
const FADE = 120;
/** A window nobody sees draws no frames. The show is over then as well. */
const AT_MOST = 3000;
/** Width and height of the cloud's picture. */
const CLOUD = 1024;

const VERTEX = `
attribute vec2 corner;
void main() { gl_Position = vec4(corner, 0., 1.); }`;

const NOISE = `
precision highp float;
float hash(vec2 p) {
  p = fract(p * vec2(123.34, 456.21));
  p += dot(p, p + 45.32);
  return fract(p.x * p.y);
}
/* Repeats after "around" cells sideways, so that it closes around a circle. */
float noise(vec2 p, float around) {
  vec2 i = floor(p), f = fract(p);
  f = f * f * (3. - 2. * f);
  float left = mod(i.x, around), right = mod(i.x + 1., around);
  return mix(mix(hash(vec2(left, i.y)), hash(vec2(right, i.y)), f.x),
             mix(hash(vec2(left, i.y + 1.)), hash(vec2(right, i.y + 1.)), f.x), f.y);
}`;

/** The cloud takes the most work and only grows, so it is drawn once: red is gas, green its bright veins, blue the hue. */
const CLOUD_PICTURE = `${NOISE}
const mat2 TURN = mat2(1.6, 1.2, -1.2, 1.6);
float gas(vec2 p) {
  float sum = 0., part = .5;
  for (int i = 0; i < 5; i++) { sum += part * noise(p, 1e4); p = TURN * p; part *= .5; }
  return sum;
}
float veins(vec2 p) {
  float sum = 0., part = .5;
  for (int i = 0; i < 4; i++) { float ridge = 1. - abs(2. * noise(p, 1e4) - 1.); sum += part * ridge * ridge; p = TURN * p; part *= .5; }
  return sum;
}
void main() {
  vec2 p = (gl_FragCoord.xy / ${CLOUD}. - .5) * 3.;
  vec2 bend = vec2(gas(p * 1.6 + 4.1), gas(p * 1.6 + 11.7)) - .5;
  gl_FragColor = vec4(gas(p * 2.2 + bend * 3.1 + 7.), veins(p * 2.4 + bend * 2.6 + 2.), bend.y + .5, 1.);
}`;

const SHOW = `${NOISE}
uniform vec2 size;         // of the drawing, in its own pixels
uniform float density;     // its pixels per CSS pixel
uniform float time;        // seconds
uniform vec3 top, bottom;  // the sky
uniform vec3 light;
uniform sampler2D cloud;

const float BURST = .34, THREADS = 130.;
const vec3 WHITE = vec3(1., .985, .96), ROSE = vec3(.86, .45, .56), WARM = vec3(.97, .68, .48);

void main() {
  float corner = length(size) * .5;
  // 1 is the distance to a corner. The middle is never exactly 0, which has no angle.
  vec2 p = (gl_FragCoord.xy - size * .5 + .01) / corner;
  float r = length(p), angle = atan(p.y, p.x) / 6.2831853 + .5;
  float px = corner / density;  // CSS pixels in one unit
  vec3 c = vec3(0.);
  float open = 0.;              // how much of the page can be seen
  float s = time - BURST;       // seconds since the burst
  float front = s > 0. ? 1.6 * (1. - exp(-3.5 * s)) : 0.;

  if (s <= 0.) {
    // Threads of light fall in, and the star gets brighter and smaller.
    float fall = time / BURST;
    float one = floor(angle * THREADS), side = fract(angle * THREADS) - .5;
    float thread = pow(noise(vec2(one, r * 6. + time * 9. + hash(vec2(one, 3.)) * 9.), THREADS), 6.) * exp(-side * side * 26.);
    // Close to the star they are finer than a pixel and would break into dots.
    thread *= smoothstep(1., 3.5, r * corner * 6.2831853 / THREADS);
    c += light * thread * (1. - smoothstep(0., .8 * (1. - fall * fall) + .02, r)) * fall * 4.;
    c += fall * fall * (WHITE * exp(-r * px / (3. + 7. * (1. - fall))) * 1.6 + light * exp(-r * px / (42. - 22. * fall)) * .55);
  } else {
    // The burst: white in the middle, and blue reaches farthest.
    float flash = exp(-s * 15.);
    float beams = .62 + .5 * noise(vec2(angle * 60., s * 3.), 60.) + .26 * noise(vec2(angle * 190., 7.), 190.);
    c += mix(WHITE, light, smoothstep(.03, .14, s))
      * (2.6 * exp(-r * r * 80. - s * 7.) + 2.2 * flash * exp(-r * vec3(7.2, 5.2, 3.9)) * mix(1., beams, smoothstep(.05, .4, r)));

    // The gas is blown up with the front, so it grows without turning.
    float q = r / front;
    vec2 at = p / front * (1.9 - .5 * q) / 3. + .5;
    vec3 far = texture2D(cloud, at).rgb;
    vec3 here = texture2D(cloud, at + (far.gb - .5) * .05 * s).rgb;
    float gas = here.r, veins = here.g;
    // The middle clears first. What is left is a torn shell that gets thinner.
    float hollow = smoothstep(0., .86, q + (gas - .5) * .9 - .12 * exp(-s * 9.));
    float inside = (1. - smoothstep(.86, 1.01, q)) * mix(1., hollow, smoothstep(.03, .26, s));
    inside *= mix(1., exp(-q * q * 4.), exp(-s * 18.));  // a ball of light at first, without an edge
    float cool = exp(-s * 3.1);
    float body = inside * smoothstep(.36 + .2 * s, .82, gas + .18 * veins) * cool;
    float rim = smoothstep(.45, 1., q + (gas - .5) * .6);
    // Its colors get deeper as it cools.
    vec3 hue = pow(mix(light, mix(ROSE, WARM, smoothstep(.4, .62, here.b)), rim * .85), vec3(1. + 1.6 * s));
    c += hue * body * 1.25 + mix(light, WHITE, .45) * inside * pow(veins, 4.) * cool * 1.6;
    c += light * light * inside * cool * .3;

    // The night tears open where the cloud is thin, from the middle to the corners.
    open = max(smoothstep(-.08, .22, front - r - gas * .3) * smoothstep(0., .1, s), smoothstep(.26, .44, s));

    // The shock runs ahead, thin and uneven, and leaves the window.
    float ring = exp(-abs(r - front + (gas - .5) * .05 * smoothstep(0., .4, s)) * px / (1.8 + 12. * s));
    c += mix(WHITE, light, smoothstep(0., .3, s)) * ring * exp(-s * 4.) * (.25 + 1.3 * gas * gas);

    // What stays of the star.
    c += WHITE * exp(-r * px / 2.2) * exp(-s * 4.) * 1.4 + light * exp(-r * px / 46.) * exp(-s * 6.) * .5;

    // Sparks.
    for (int i = 0; i < 2; i++) {
      float many = 53. + float(i) * 38., one = floor(angle * many);
      float a = hash(vec2(one, float(i) * 7.1)), b = hash(vec2(one * 1.7, 3.3 + float(i)));
      float turn = (one + .5 + .6 * (b - .5)) / many * 6.2831853 - 3.1415927;
      vec2 way = vec2(cos(turn), sin(turn));
      float along = dot(p, way) - front * (.35 + .72 * a), across = length(p - way * dot(p, way));
      c += mix(light, WARM, step(.72, b)) * step(.35, a) * 1.1
        * exp(-across * px) * exp(-abs(along) / (.004 + .05 * exp(-s * 5.))) * exp(-s * (3.5 + 3. * b));
    }
  }
  // Two fine rays, as an eye sees a very bright point. They flare up with the burst.
  float glint = s <= 0. ? pow(time / BURST, 3.) : exp(-s * 14.);
  vec2 off = abs(p) * px / (s <= 0. ? 1. : 1. + s * 6.);
  c += light * glint * .9 * (exp(-off.y / 1.1 - off.x / 150.) + exp(-off.x / 1.1 - off.y / 90.));

  c = (1. - exp(-c * 1.35)) * (1. - smoothstep(.13, .86, s));

  // The night stands before the page until the burst has passed over it.
  float night = (1. - open) * smoothstep(0., .14, time);
  vec3 sky = mix(mix(bottom, top, smoothstep(-.2, 1.1, gl_FragCoord.y / size.y)), light, open * .5);
  float bright = max(c.r, max(c.g, c.b));
  float alpha = 1. - (1. - night) * (1. - bright);
  float grain = (hash(gl_FragCoord.xy + time) - .5) / 255.;
  gl_FragColor = vec4(sky * night * (1. - bright) + c + grain * alpha, alpha);
}`;

/** `#rrggbb` as the shader wants it. */
const color = (style: CSSStyleDeclaration, name: string): number[] =>
  (style.getPropertyValue(name).match(/[\da-f]{2}/gi) ?? ["0", "0", "0"]).map(part => parseInt(part, 16) / 255);

function compile(gl: WebGLRenderingContext, fragment: string): WebGLProgram {
  const program = gl.createProgram()!;
  for (const [kind, text] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, fragment]] as const) {
    const shader = gl.createShader(kind)!;
    gl.shaderSource(shader, text);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.bindAttribLocation(program, 0, "corner");
  gl.linkProgram(program);
  return program;
}

/** Before the first frame: wait for the shaders, draw the cloud's picture, choose the size. */
function prepare(gl: WebGLRenderingContext, programs: WebGLProgram[], canvas: HTMLCanvasElement, host: HTMLElement): ((time: number) => void) | null {
  if (!gl.getShaderPrecisionFormat(gl.FRAGMENT_SHADER, gl.HIGH_FLOAT)?.precision) return null;
  const [picture, show] = programs;
  if (!programs.every(program => gl.getProgramParameter(program, gl.LINK_STATUS))) return null;

  // One triangle covers everything.
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, CLOUD, CLOUD, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  gl.bindFramebuffer(gl.FRAMEBUFFER, gl.createFramebuffer());
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
  gl.viewport(0, 0, CLOUD, CLOUD);
  gl.useProgram(picture);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  gl.generateMipmap(gl.TEXTURE_2D);

  gl.useProgram(show);
  const at = (name: string) => gl.getUniformLocation(show, name);
  const style = getComputedStyle(host);
  gl.uniform3fv(at("top"), color(style, "--nova-top"));
  gl.uniform3fv(at("bottom"), color(style, "--nova-bottom"));
  gl.uniform3fv(at("light"), color(style, "--nova-light"));
  const size = at("size"), density = at("density"), clock = at("time");

  const draw = (time: number) => { gl.uniform1f(clock, time); gl.drawArrays(gl.TRIANGLES, 0, 3); };
  /** Reading one pixel waits for the drawing. The first one also waits for the driver, so the second counts. */
  const cost = () => {
    let start = 0;
    for (let i = 0; i < 2; i++) { start = performance.now(); draw(HEAVIEST); gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4)); }
    return performance.now() - start;
  };
  /** The light is soft: one pixel for each CSS pixel is enough on a Retina screen too. */
  const resize = (scale: number) => {
    canvas.width = Math.max(1, Math.round(host.clientWidth * scale));
    canvas.height = Math.max(1, Math.round(host.clientHeight * scale));
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.uniform2f(size, canvas.width, canvas.height);
    gl.uniform1f(density, scale);
  };
  resize(.5);
  if (cost() > TOO_SLOW) return null;
  resize(1);
  if (cost() > SLOW) resize(.5);
  draw(0);
  return draw;
}

let playing: Supernova | null = null;

/** Get it ready over `host`, which must be positioned. It plays once. */
export function supernova(host: HTMLElement): Supernova {
  if (playing) return playing;
  const nothing: Supernova = { start() {}, done: Promise.resolve(), end() {} };
  if (!prefersMotion()) return nothing;

  const canvas = document.createElement("canvas");
  canvas.className = "supernova";
  canvas.setAttribute("aria-hidden", "true");
  host.append(canvas);
  // In a Mac with two graphics cards the small one is enough. Without any, the page appears alone.
  const gl = canvas.getContext("webgl", { antialias: false, depth: false, powerPreference: "low-power", failIfMajorPerformanceCaveat: true });
  const remove = () => { canvas.remove(); gl?.getExtension("WEBGL_lose_context")?.loseContext(); };
  // The first time they take the driver half a second. It works on both side by side, and the page
  // does not wait as long as it does not ask how it went.
  let programs: WebGLProgram[] | null = null;
  try { programs = gl && [compile(gl, CLOUD_PICTURE), compile(gl, SHOW)]; } catch { /* The card went away meanwhile. */ }
  if (!gl || !programs) { remove(); return nothing; }

  let draw: ReturnType<typeof prepare> = null;
  let time = 0, last: number | null = null, late = 0, strength = 1, fading = false, request = 0;
  let resolve = () => {};
  const done = new Promise<void>(settle => { resolve = settle; });
  const listeners = new AbortController();
  const start = () => {
    // A key may have ended it before.
    if (!playing || draw) return;
    try { draw = prepare(gl, programs, canvas, host); } catch { /* As above. */ }
    if (draw) request = requestAnimationFrame(frame); else finish();
  };
  const finish = () => {
    playing = null;
    listeners.abort();
    cancelAnimationFrame(request);
    clearTimeout(limit);
    remove();
    resolve();
  };
  const end = () => { if (request) fading = true; else finish(); };
  const frame = (now: number) => {
    const passed = now - (last ?? now);
    last = now;
    late = passed > TOO_SLOW ? late + 1 : 0;
    if (late === 3) end();
    // After one long frame it goes on where it was, so nobody sees half a burst.
    time += Math.min(passed, TOO_SLOW) / 1000;
    if (fading) strength -= passed / FADE;
    if (time >= LENGTH || strength <= 0) return finish();
    canvas.style.opacity = String(strength);
    draw!(time);
    request = requestAnimationFrame(frame);
  };
  const limit = setTimeout(finish, AT_MOST);
  const { signal } = listeners;
  // The key that opened the window may still be down.
  window.addEventListener("keydown", event => { if (!event.repeat) end(); }, { capture: true, signal });
  window.addEventListener("pointerdown", end, { capture: true, signal });
  canvas.addEventListener("webglcontextlost", finish, { signal });

  playing = { start, done, end };
  return playing;
}
