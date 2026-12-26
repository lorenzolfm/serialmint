const VERTEX = `#version 300 es
in vec2 corner;
void main() { gl_Position = vec4(corner, 0., 1.); }`;

const FRAGMENT = `#version 300 es
precision highp float;
uniform vec2 size;
uniform vec2 light;
uniform vec2 center;
uniform vec4 plate;
uniform float scale;
uniform float bevel;
uniform sampler2D relief;
out vec4 color;
const float TAU = 6.2831853;
const float RING = 84.;
const float RIM = 15.;

float hash(vec2 p) {
  p = fract(p * vec2(123.34, 456.21));
  p += dot(p, p + 45.32);
  return fract(p.x * p.y);
}
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  f = f * f * (3. - 2. * f);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x),
    mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
}
float reach(vec2 p) {
  vec2 q = (p - plate.xy) / plate.zw;
  if (q.x <= 0. || q.y <= 0. || q.x >= 1. || q.y >= 1.) return -60.;
  return texture(relief, q).r;
}
float rise(vec2 p) {
  float t = clamp(reach(p) / bevel, 0., 1.);
  return t * t * (3. - 2. * t);
}
vec3 studio(vec3 r) {
  float up = r.y + r.x * .35;
  vec3 c = mix(vec3(.13, .035, .012), vec3(.58, .21, .085), smoothstep(-.75, .05, up));
  c = mix(c, vec3(.92, .44, .215), smoothstep(-.02, .42, up));
  c = mix(c, vec3(1.75, 1.2, .84),
    smoothstep(.40, .56, up) * (1. - smoothstep(.70, .98, up)));
  float key = max(dot(r, normalize(vec3(light, 1.85))), 0.);
  return c + vec3(1.9, 1.38, .98) * pow(key, 40.) + vec3(.60, .31, .16) * pow(key, 5.);
}
vec3 enamel(vec2 p, vec3 P, vec3 L, vec3 H, float d) {
  vec2 q = vec2(p.x - center.x, center.y - p.y);
  float r = max(length(q), 1.);
  vec2 R = q / r, T = vec2(-R.y, R.x);
  float rays = 90. * exp2(floor(log2(r / RING)));
  float k = TAU / 46., sway = 6.5;
  float turn = fract(rays * (atan(q.y, q.x) + sway * sin(k * r) / r) / TAU);
  vec2 along = normalize(R + T * sway * k * cos(k * r));
  float ridge = abs(turn - .5) * 2.;
  float flank = smoothstep(0., .5, 1. - abs(ridge - .5) * 2.);
  vec3 n = normalize(vec3(vec2(-along.y, along.x) * sign(turn - .5) * .3 * flank, 1.));
  float tilt = dot(vec3(along, 0.), H);
  float sheen = pow(max(1. - tilt * tilt, 0.), 46.);
  float facet = pow(max(dot(n, H), 0.), 60.);
  float ring = fract(log2(r / RING));
  float metal = .40 + .55 * max(dot(n, L), 0.) + .95 * sheen * (.55 + .45 * ridge)
    + 1.25 * facet * sheen + .30 * facet;
  metal *= .86 + .14 * ridge;
  metal *= mix(.74, 1., smoothstep(0., 2.2, min(ring, 1. - ring) * r * .693));
  vec3 glass = pow(vec3(.245, .715, .490), vec3(1. + .55 * (1. - smoothstep(0., 16., -d))));
  vec3 c = glass * metal * 1.12 + vec3(.055, .085, .07) * sheen * ridge;
  c += .255 * vec3(1., 1.1, 1.05)
    * pow(max(dot(normalize(vec3(P.xy * .16, 1.)), H), 0.), 420.);
  return c * (1. - .5 * smoothstep(-3.5, 2.5, reach(p + vec2(-L.x, L.y) * 7.)));
}
void main() {
  vec2 all = size / scale;
  vec2 p = vec2(gl_FragCoord.x, size.y - gl_FragCoord.y) / scale;
  vec3 P = vec3(p.x - all.x * .5, all.y * .5 - p.y, 0.) / (all.x * .5);
  vec3 L = normalize(vec3(light * 1.5, 1.1) - P * vec3(.8, .8, 1.));
  vec3 V = normalize(vec3(0., 0., 2.6) - P);
  float d = reach(p);
  vec3 c = enamel(p, P, L, normalize(L + V), d);
  vec2 x = vec2(.9, 0.), y = vec2(0., .9);
  vec2 slope = vec2(rise(p + x) - rise(p - x), rise(p + y) - rise(p - y)) / 1.8 * bevel * .62;
  vec2 wave = vec2(noise(p * .0065) - .5, noise(p * .0075 + 9.) - .5) * .3;
  vec3 m = normalize(vec3(wave.x - slope.x, wave.y + slope.y, 1.));
  c = mix(c, studio(reflect(-V, m)), smoothstep(-.6 / scale - .2, .6 / scale + .2, d));
  c *= 1. - .30 * smoothstep(.6, 1.2, length(P.xy * vec2(.95, 1.25)));
  float low = all.y - p.y;
  vec3 reed = normalize(vec3(sin(p.x * TAU / 7.) * .75, .16 + .5 * smoothstep(9., RIM, low), 1.));
  c = mix(c, studio(reflect(-V, reed)) * .92, smoothstep(RIM + .5, RIM - .5, low));
  c *= 1. - .6 * smoothstep(3., 0., abs(low - RIM - 1.5));
  c = c * (1. + c * .12) / (1. + c * .42) * 1.1;
  c = pow(clamp(c, 0., 1.), vec3(1. / 2.2));
  color = vec4(c + (hash(gl_FragCoord.xy) - .5) / 190., 1.);
}`;

const PIXELS_MAX = 2.6e6;
const REST = [-0.5, 0.55];
const SWEEP_SECONDS = 4.5;
const SLOW_SECONDS = 0.045;
const FAR = 1e9;

function transform(grid, width, height) {
  const longest = Math.max(width, height);
  const line = new Float32Array(longest);
  const hull = new Int32Array(longest);
  const bounds = new Float32Array(longest + 1);
  const along = (start, stride, length) => {
    for (let i = 0; i < length; i++) line[i] = grid[start + i * stride];
    let top = 0;
    hull[0] = 0;
    bounds[0] = -Infinity;
    bounds[1] = Infinity;
    for (let i = 1; i < length; i++) {
      let meet = 0;
      do {
        const last = hull[top];
        meet = (line[i] - line[last] + i * i - last * last) / (2 * (i - last));
        if (meet > bounds[top]) break;
        top--;
      } while (top >= 0);
      top++;
      hull[top] = i;
      bounds[top] = meet;
      bounds[top + 1] = Infinity;
    }
    for (let i = 0, at = 0; i < length; i++) {
      while (bounds[at + 1] < i) at++;
      grid[start + i * stride] = line[hull[at]] + (i - hull[at]) ** 2;
    }
  };
  for (let x = 0; x < width; x++) along(x, width, height);
  for (let y = 0; y < height; y++) along(y * width, 1, width);
  return grid;
}

function smooth(field, width, height) {
  const pass = (step, from, to) => {
    for (let i = 2 * width; i < field.length - 2 * width; i++) {
      to[i] =
        (from[i - 2 * step] + from[i + 2 * step] + 4 * (from[i - step] + from[i + step])) / 16 +
        from[i] * 0.375;
    }
  };
  const other = field.slice();
  for (let round = 0; round < 3 && height > 4; round++) {
    pass(1, field, other);
    pass(width, other, field);
  }
  return field;
}

function signedDistances(alpha, width, height, fine) {
  const outside = new Float32Array(alpha.length);
  const inside = new Float32Array(alpha.length);
  for (let i = 0; i < alpha.length; i++) {
    const a = alpha[i];
    outside[i] = a <= 0 ? FAR : Math.max(0, 0.5 - a) ** 2;
    inside[i] = a >= 1 ? FAR : Math.max(0, a - 0.5) ** 2;
  }
  transform(outside, width, height);
  transform(inside, width, height);
  for (let i = 0; i < alpha.length; i++) {
    inside[i] = (Math.sqrt(inside[i]) - Math.sqrt(outside[i])) / fine;
  }
  return smooth(inside, width, height);
}

function built(gl) {
  const program = gl.createProgram();
  for (const [type, source] of [
    [gl.VERTEX_SHADER, VERTEX],
    [gl.FRAGMENT_SHADER, FRAGMENT],
  ]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const corner = gl.getAttribLocation(program, "corner");
  gl.enableVertexAttribArray(corner);
  gl.vertexAttribPointer(corner, 2, gl.FLOAT, false, 0, 0);
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  const names = ["size", "light", "center", "plate", "scale", "bevel"];
  return Object.fromEntries(names.map((name) => [name, gl.getUniformLocation(program, name)]));
}

function lettering(title, hero, plate, fine) {
  const { fontSize, fontFamily, letterSpacing } = getComputedStyle(title);
  const width = Math.ceil(plate.width * fine);
  const height = Math.ceil(plate.height * fine);
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const pen = canvas.getContext("2d", { willReadFrequently: true });
  pen.scale(width / plate.width, height / plate.height);
  pen.font = `${fontSize} ${fontFamily}`;
  pen.letterSpacing = letterSpacing;
  for (const { firstChild } of title.children) {
    const range = document.createRange();
    range.selectNodeContents(firstChild);
    const box = range.getBoundingClientRect();
    const { fontBoundingBoxAscent: above, fontBoundingBoxDescent: below } = pen.measureText("i");
    const baseline = box.top + (box.height - above - below) / 2 + above;
    pen.fillText(firstChild.data, box.left - hero.left - plate.x, baseline - hero.top - plate.y);
  }
  const { data } = pen.getImageData(0, 0, width, height);
  const alpha = new Float32Array(width * height);
  for (let i = 0; i < alpha.length; i++) alpha[i] = data[i * 4 + 3] / 255;
  return { width, height, field: signedDistances(alpha, width, height, fine) };
}

function wordmark(header) {
  const canvas = header.querySelector("canvas");
  const title = header.querySelector("h1");
  const gl = canvas?.getContext("webgl2", {
    alpha: false,
    antialias: false,
    failIfMajorPerformanceCaveat: true,
  });
  if (!gl || !title) return;
  const uniforms = built(gl);
  if (!uniforms) return;

  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const light = [...REST];
  const target = [...REST];
  let detail = 1;
  let onScreen = true;
  let sweptSeconds = 0;
  let frame = 0;
  let last = 0;
  let slowFrames = 0;

  const lay = () => {
    const hero = header.getBoundingClientRect();
    const text = title.getBoundingClientRect();
    if (hero.width === 0 || hero.height === 0) return;
    const scale =
      Math.min(devicePixelRatio, Math.sqrt(PIXELS_MAX / (hero.width * hero.height))) * detail;
    canvas.width = Math.round(hero.width * scale);
    canvas.height = Math.round(hero.height * scale);
    gl.viewport(0, 0, canvas.width, canvas.height);
    const margin = 30;
    const plate = { x: 0, y: text.top - hero.top - margin, width: hero.width };
    plate.height = text.height + 2 * margin;
    const { width, height, field } = lettering(title, hero, plate, Math.min(scale * 1.4, 2));
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.R16F, width, height, 0, gl.RED, gl.FLOAT, field);
    gl.uniform2f(uniforms.size, canvas.width, canvas.height);
    gl.uniform4f(uniforms.plate, plate.x, plate.y, plate.width, plate.height);
    gl.uniform2f(uniforms.center, hero.width / 2, text.top - hero.top + text.height * 0.55);
    gl.uniform1f(uniforms.scale, scale);
    gl.uniform1f(uniforms.bevel, Number.parseFloat(getComputedStyle(title).fontSize) * 0.026);
  };

  const draw = () => {
    gl.uniform2f(uniforms.light, light[0], light[1]);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };

  const tick = (now) => {
    frame = 0;
    const passed = last === 0 ? 0 : (now - last) / 1000;
    last = now;
    if (passed > SLOW_SECONDS && passed < 1) slowFrames++;
    if (slowFrames > 12 && detail === 1) {
      detail = 0.6;
      slowFrames = 0;
      lay();
    } else if (slowFrames > 12) {
      light.splice(0, 2, ...REST);
      draw();
      return;
    }
    const step = Math.min(passed, 0.1);
    let moving = false;
    if (sweptSeconds < SWEEP_SECONDS) {
      sweptSeconds += step;
      const left = (1 - Math.min(sweptSeconds / SWEEP_SECONDS, 1)) ** 3;
      light[0] = target[0] + left * 3.4 * Math.cos(left * 4.4);
      light[1] = target[1] + left * 1.3 * Math.sin(left * 5);
      moving = true;
    } else {
      const share = 1 - Math.exp(-step * 5);
      for (const axis of [0, 1]) {
        const gap = target[axis] - light[axis];
        light[axis] += gap * share;
        moving ||= Math.abs(gap) > 0.002;
      }
    }
    draw();
    if (moving) wake();
    else last = 0;
  };

  const wake = () => {
    if (frame === 0 && onScreen && !still.matches) frame = requestAnimationFrame(tick);
  };

  const aim = (x, y) => {
    target[0] = Math.max(-1.4, Math.min(1.4, x));
    target[1] = Math.max(-0.7, Math.min(1.1, y));
    wake();
  };

  lay();
  draw();
  document.documentElement.classList.add("struck");
  wake();

  header.addEventListener("pointermove", (event) => {
    const box = header.getBoundingClientRect();
    sweptSeconds = SWEEP_SECONDS;
    const across = (event.clientX - box.left) / box.width;
    const down = (event.clientY - box.top) / box.height;
    aim(across * 2.6 - 1.3, 1 - down * 1.5);
  });
  addEventListener(
    "scroll",
    () => {
      const share = scrollY / header.offsetHeight;
      if (share < 1) aim(REST[0] + share * 2.2, REST[1] - share * 0.8);
    },
    { passive: true },
  );
  new IntersectionObserver(([entry]) => {
    onScreen = entry.isIntersecting;
    last = 0;
    wake();
  }).observe(header);
  let settle = 0;
  new ResizeObserver(() => {
    clearTimeout(settle);
    settle = setTimeout(() => {
      lay();
      draw();
    }, 120);
  }).observe(header);
  canvas.addEventListener("webglcontextlost", () => {
    document.documentElement.classList.remove("struck");
    onScreen = false;
  });
}

const header = document.querySelector(".hero");
if (header) {
  document.fonts.load('100px "Abril Fatface"', "serialmint").then(() => wordmark(header));
}
