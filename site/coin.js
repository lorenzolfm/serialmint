const VERTEX = `#version 300 es
layout(location = 0) in vec2 corner;
void main() { gl_Position = vec4(corner, 0., 1.); }`;

const FRAGMENT = `#version 300 es
precision highp float;
uniform vec2 middle;
uniform float radius;
uniform float lift;
uniform mat3 turn;
uniform sampler2D relief;
out vec4 color;
const float HALF = .115;
const float REEDS = 88.;
const vec2 DROP = vec2(.10, -.13);
const vec2 DROP_LIFTED = vec2(.55, -1.15);
const float BLUR = .10;
const float BLUR_LIFTED = .55;

vec3 room(vec3 d) {
  float key = dot(d, normalize(vec3(-.66, .70, .42)));
  vec3 c = mix(vec3(.05, .055, .05), vec3(.62, .70, .66), smoothstep(-.8, .9, d.y - d.x * .35));
  c += vec3(2.7, 2.5, 2.2) * smoothstep(.70, 1., key);
  c += vec3(2.6, 2.5, 2.3) * smoothstep(.93, .985, key);
  c += vec3(.9, 1.15, 1.05) * smoothstep(.86, .97, dot(d, normalize(vec3(.92, -.18, .36))));
  return c;
}
float level(vec2 q, float side) {
  vec4 s = texture(relief, q * .5 + .5);
  return side > 0. ? s.r : s.g;
}
vec4 strike(vec2 p) {
  vec3 eye = vec3(0., 0., 7.) * turn;
  vec3 ray = normalize(vec3(p, -7.)) * turn;
  float near = 1e9;
  vec3 n = vec3(0.);
  float shade = 1.;
  float side = ray.z < 0. ? 1. : -1.;
  float t = (side * HALF - eye.z) / ray.z;
  vec3 at = eye + ray * t;
  float away = length(at.xy);
  if (away <= 1.) {
    near = t;
    vec2 q = vec2(at.x * side, at.y);
    float e = max(.004, .75 / radius);
    float h = level(q, side);
    vec2 slope = vec2(level(q + vec2(e, 0.), side) - level(q - vec2(e, 0.), side),
      level(q + vec2(0., e), side) - level(q - vec2(0., e), side)) / (2. * e);
    n = normalize(vec3(at.x * .20 - slope.x * side * .13, at.y * .20 - slope.y * .13, 1.));
    n = normalize(n + vec3(at.xy * side / max(away, .001), 0.) * smoothstep(.955, 1., away) * .9);
    n.z *= side;
    shade = mix(.62, 1., smoothstep(.30, .80, h));
  }
  float a = dot(ray.xy, ray.xy), b = dot(eye.xy, ray.xy), c = dot(eye.xy, eye.xy) - 1.;
  float disc = b * b - a * c;
  if (disc > 0.) {
    float s = (-b - sqrt(disc)) / a;
    vec3 rim = eye + ray * s;
    if (abs(rim.z) <= HALF && s < near) {
      near = s;
      float fine = smoothstep(26., 60., radius);
      float reed = sin(atan(rim.y, rim.x) * REEDS);
      vec2 tangent = vec2(-rim.y, rim.x);
      n = normalize(vec3(rim.xy + tangent * reed * .55 * fine,
        sign(rim.z) * smoothstep(HALF * .62, HALF, abs(rim.z)) * .9));
      shade = mix(.92, .66 + .34 * reed, fine);
    }
  }
  if (near > 1e8) return vec4(0.);
  vec3 N = turn * n, V = -(turn * ray);
  float facing = max(dot(N, V), 0.);
  vec3 copper = vec3(.97, .365, .155);
  vec3 tint = copper + (1. - copper) * pow(1. - facing, 5.);
  vec3 L = normalize(vec3(-.55, .75, .60));
  vec3 lit = room(reflect(-V, N)) * tint * .70
    + copper * (.10 + .42 * max(dot(N, L), 0.));
  lit *= shade;
  return vec4(lit, 1.);
}
void main() {
  vec2 p = (gl_FragCoord.xy - middle) / radius;
  vec4 sum = vec4(0.);
  if (length(p) < 1.25) {
    for (int i = 0; i < 9; i++) {
      vec2 o = mat2(.949, .316, -.316, .949) * (vec2(i % 3, i / 3) - 1.) * .36;
      sum += strike(p + o / radius);
    }
    sum /= 9.;
  }
  vec3 lit = sum.rgb / max(sum.a, .001);
  lit = lit * (1. + lit * .10) / (1. + lit * .55);
  lit = pow(max(lit, 0.), vec3(1. / 2.2));

  vec3 axis = turn * vec3(0., 0., 1.);
  float fits = (middle.y / radius - 1. - BLUR + DROP.y) / (BLUR_LIFTED - DROP_LIFTED.y);
  float high = min(lift, max(fits, 0.));
  vec2 q = p - DROP - DROP_LIFTED * high;
  float flat_ = length(axis.xy);
  vec2 lean = flat_ > .001 ? axis.xy / flat_ : vec2(1., 0.);
  float thin = max(abs(axis.z), .0) + flat_ * HALF;
  vec2 s = vec2(dot(q, lean) / max(thin, .12), dot(q, vec2(-lean.y, lean.x)));
  float blur = BLUR + BLUR_LIFTED * high;
  float shadow = (1. - smoothstep(1. - blur, 1. + blur, length(s))) * mix(.42, .20, high);

  float alpha = sum.a + shadow * (1. - sum.a);
  color = vec4(lit * sum.a + vec3(.039, .169, .153) * shadow * (1. - sum.a), alpha);
}`;

const SPAN = 600;
const PULL = 2700;
const STEP = 6200;
const REST_FOR = 2600;
const SETTLE = 1.5;
const REST = { yaw: -0.38, pitch: -0.2 };
const BOX = { baseline: 0.8835, radius: 0.15, stem: 0.476, i: 0.158, stop: 0.16 };

const PERCH = {
  s: [0.22, 0.486],
  e: [0.26, 0.486],
  r: [0.2, 0.476],
  a: [0.27, 0.486],
  l: [0.158, 0.75],
  m: [0.36, 0.483],
  n: [0.37, 0.484],
  t: [0.2, 0.639],
};

const calm = matchMedia("(prefers-reduced-motion: reduce)");
const TOGGLE_LABEL = Object.freeze({
  paused: "Play motion",
  playing: "Pause motion",
});
const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
const mix = (from, to, part) => from + (to - from) * part;

function engraving() {
  const edge = 512;
  const blank = () => {
    const sheet = document.createElement("canvas");
    sheet.width = edge;
    sheet.height = edge;
    return sheet.getContext("2d", { willReadFrequently: true });
  };
  const face = (text, size, drop) => {
    const pen = blank();
    pen.fillStyle = "#555";
    pen.fillRect(0, 0, edge, edge);
    pen.strokeStyle = "#fff";
    pen.fillStyle = "#fff";
    pen.lineWidth = 30;
    pen.beginPath();
    pen.arc(edge / 2, edge / 2, edge / 2 - 15, 0, 7);
    pen.stroke();
    for (let bead = 0; bead < 56; bead += 1) {
      const angle = (bead / 56) * Math.PI * 2;
      pen.beginPath();
      pen.arc(256 + Math.cos(angle) * 206, 256 + Math.sin(angle) * 206, 6.5, 0, 7);
      pen.fill();
    }
    pen.font = `${size}px "Abril Fatface"`;
    pen.textAlign = "center";
    pen.fillText(text, edge / 2, edge / 2 + drop);
    const soft = blank();
    soft.filter = "blur(2.2px)";
    soft.drawImage(pen.canvas, 0, 0);
    return soft.getImageData(0, 0, edge, edge).data;
  };
  const front = face("1", 390, 138);
  const back = face("sat", 190, 50);
  const pixels = new Uint8Array(edge * edge * 4);
  for (let at = 0; at < pixels.length; at += 4) {
    pixels[at] = front[at];
    pixels[at + 1] = back[at];
    pixels[at + 3] = 255;
  }
  return { edge, pixels };
}

function turning({ yaw, pitch, roll }) {
  const [a, b, c, d, e, f] = [yaw, pitch, roll].flatMap((x) => [Math.cos(x), Math.sin(x)]);
  return [
    a * e + b * d * f, c * f, a * d * f - b * e,
    b * d * e - a * f, c * e, b * f + a * d * e,
    b * c, -d, a * c,
  ];
}

function minted(canvas, density) {
  const gl = canvas.getContext("webgl2", { premultipliedAlpha: true, antialias: false });
  if (!gl) return null;
  const program = gl.createProgram();
  for (const [kind, source] of [
    [gl.VERTEX_SHADER, VERTEX],
    [gl.FRAGMENT_SHADER, FRAGMENT],
  ]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    console.error(gl.getProgramInfoLog(program));
    return null;
  }
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  const { edge, pixels } = engraving();
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, edge, edge, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
  gl.generateMipmap(gl.TEXTURE_2D);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  const to = (name) => gl.getUniformLocation(program, name);
  const [middle, radius, lift, turn] = ["middle", "radius", "lift", "turn"].map(to);
  gl.uniform2f(middle, canvas.width / 2, canvas.height / 2);
  return (pose) => {
    gl.uniform1f(radius, pose.r * density);
    gl.uniform1f(lift, pose.lift);
    gl.uniformMatrix3fv(turn, false, turning(pose));
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
}

function drawn(canvas, density) {
  const pen = canvas.getContext("2d");
  if (!pen) return null;
  return (pose) => {
    const matrix = turning(pose);
    const wide = Math.max(Math.abs(matrix[8]), 0.12);
    const { r } = pose;
    pen.setTransform(density, 0, 0, density, canvas.width / 2, canvas.height / 2);
    pen.clearRect(-SPAN / 2, -SPAN / 2, SPAN, SPAN);
    pen.rotate(Math.atan2(-matrix[7], matrix[6]));
    pen.scale(wide, 1);
    pen.rotate(-Math.atan2(-matrix[7], matrix[6]));
    const copper = pen.createLinearGradient(-r, -r, r, r);
    copper.addColorStop(0, "#f3b48b");
    copper.addColorStop(0.5, "#cf7b46");
    copper.addColorStop(1, "#8b4219");
    pen.fillStyle = copper;
    pen.beginPath();
    pen.arc(0, 0, r, 0, 7);
    pen.fill();
    pen.fillStyle = "#7a3712";
    pen.font = `${r * 1.5}px "Abril Fatface"`;
    pen.textAlign = "center";
    pen.fillText(matrix[8] > 0 ? "1" : "", 0, r * 0.53);
    pen.lineWidth = r * 0.06;
    pen.strokeStyle = "#7a3712";
    pen.beginPath();
    pen.arc(0, 0, r * 0.86, 0, 7);
    pen.stroke();
  };
}

function letters(heading, word) {
  const walk = document.createTreeWalker(heading, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const text = walk.currentNode;
    const start = text.data.indexOf(word);
    if (start < 0) continue;
    const dot = word.endsWith(".") ? word.length - 1 : word.indexOf("i");
    if (dot < 0) break;
    const middle = text.splitText(start);
    middle.splitText(word.length);
    const whole = document.createElement("span");
    whole.className = "word";
    const parts = [...word].map((letter) => {
      const part = document.createElement("span");
      part.textContent = letter;
      whole.append(part);
      return part;
    });
    middle.replaceWith(whole);
    const slot = parts[dot];
    slot.classList.add(word[dot] === "." ? "stop" : "dotless");
    return { slot, parts };
  }
  throw new Error(`no place for the coin on "${word}" in "${heading.textContent}"`);
}

function place({ slot }) {
  const box = slot.getBoundingClientRect();
  const left = box.left + scrollX;
  const top = box.top + scrollY;
  if (slot.classList.contains("socket")) {
    return { x: left + box.width / 2, y: top + box.height / 2, r: box.width / 2 - 7 };
  }
  const em = Number.parseFloat(getComputedStyle(slot).fontSize);
  const r = em * BOX.radius;
  const perch = PERCH[slot.textContent];
  if (perch) {
    return { x: left + em * perch[0], y: top + em * (BOX.baseline - perch[1] - 0.008) - r, r };
  }
  return slot.classList.contains("stop")
    ? { x: left + em * BOX.stop, y: top + em * BOX.baseline - r, r }
    : { x: left + em * BOX.i, y: top + em * (BOX.baseline - BOX.stem - 0.008) - r, r };
}

function press(slot) {
  slot.animate(
    [
      { transform: "none", easing: "ease-out" },
      { transform: "translateY(0.045em)", offset: 0.25, easing: "ease-in-out" },
      { transform: "none" },
    ],
    { duration: 260 },
  );
}

function knock({ slot, parts, light }, force) {
  if (!parts || slot.classList.contains("stop")) return;
  if (light) {
    press(slot);
    return;
  }
  const hit = parts.indexOf(slot);
  parts.forEach((part, at) => {
    const away = Math.abs(at - hit);
    const push = (force * 0.05) / (1 + away * 0.9);
    part.animate(
      [
        { transform: "none", easing: "ease-out" },
        { transform: `translateY(${push}em)`, offset: 0.22, easing: "ease-in-out" },
        { transform: `translateY(${-push * 0.42}em)`, offset: 0.55, easing: "ease-in-out" },
        { transform: "none" },
      ],
      { duration: 420, delay: away * 34 },
    );
  });
}

function throwing(paint, canvas, motion) {
  const pose = { x: 0, y: 0, r: 20, lift: 0, ...REST, roll: 0 };
  const aim = { yaw: 0, pitch: 0 };
  const lean = { yaw: 0, pitch: 0 };
  let flight = null;
  let home = null;
  let ticking = 0;
  let landed = null;

  const show = () => {
    canvas.style.transform = `translate(${pose.x - SPAN / 2}px, ${pose.y - SPAN / 2}px)`;
    paint({ ...pose, yaw: pose.yaw + lean.yaw, pitch: pose.pitch + lean.pitch });
  };
  const land = () => {
    const tell = landed;
    landed = null;
    tell?.();
  };
  const fly = (now) => {
    const mine = flight;
    const { from, to, apex, up, down, start, spins, way, high, pull } = mine;
    const time = (now - start) / 1000;
    const whole = up + down;
    if (time < whole) {
      const part = time / whole;
      const fall = time - up;
      pose.x = mix(from.x, to.x, part);
      pose.y = fall < 0 ? apex + 0.5 * pull * fall * fall : mix(apex, to.y, (fall / down) ** 2);
      pose.lift = up > 0 ? Math.sin(Math.PI * part) : Math.cos((Math.PI / 2) * part);
      pose.lift *= high;
      const near = mix(from.r, to.r, part);
      pose.r = near * (1 + pose.lift * 1.35 * Math.min(1, 56 / near));
      pose.pitch = REST.pitch + Math.PI * 2 * spins * part;
      pose.roll = way * Math.sin(Math.PI * part) * 0.5;
      pose.yaw = REST.yaw;
      return true;
    }
    if (!mine.over) {
      mine.over = true;
      Object.assign(pose, to, REST, { lift: 0, roll: 0 });
      knock(home, clamp((pull * down) / 1500, 0.35, 1));
      land();
      if (flight !== mine) return true;
    }
    const after = time - whole;
    const settle = Math.min(after / SETTLE, 1);
    let bounce = PULL * down * 0.27;
    let clock = after;
    while (bounce > 30 && clock > (2 * bounce) / PULL) {
      clock -= (2 * bounce) / PULL;
      bounce *= 0.36;
    }
    pose.x = to.x;
    pose.y = to.y - (bounce > 30 ? bounce * clock - 0.5 * PULL * clock * clock : 0);
    pose.r = to.r;
    pose.lift = 0;
    pose.pitch = REST.pitch;
    pose.roll = 0;
    pose.yaw = REST.yaw + way * Math.PI * 2 * (1 - (1 - settle) ** 3);
    return settle < 1;
  };
  const tick = (now) => {
    ticking = 0;
    const flying = flight !== null && fly(now);
    if (!flying) flight = null;
    lean.yaw += (aim.yaw - lean.yaw) * 0.12;
    lean.pitch += (aim.pitch - lean.pitch) * 0.12;
    show();
    const leaning = Math.abs(aim.yaw - lean.yaw) + Math.abs(aim.pitch - lean.pitch) > 0.004;
    if (flying || leaning) wake();
  };
  const wake = () => {
    if (!ticking) ticking = requestAnimationFrame(tick);
  };
  const halt = (slot = null) => {
    if (ticking) cancelAnimationFrame(ticking);
    ticking = 0;
    flight = null;
    aim.yaw = 0;
    aim.pitch = 0;
    lean.yaw = 0;
    lean.pitch = 0;
    if (slot) home = slot;
    if (home) {
      Object.assign(pose, place(home), REST, { lift: 0, roll: 0 });
      show();
    }
    land();
  };

  return {
    get busy() {
      return flight !== null;
    },
    stop: () => {
      if (ticking) cancelAnimationFrame(ticking);
      ticking = 0;
      flight = null;
      landed = null;
    },
    settle: () => {
      if (!home) return;
      const to = place(home);
      if (flight) {
        flight.to = to;
        return;
      }
      Object.assign(pose, to);
      show();
    },
    tilt: (yaw, pitch) => {
      if (motion.quiet) return;
      aim.yaw = yaw;
      aim.pitch = pitch;
      wake();
    },
    halt,
    send: (slot, { toss = false, onLand = null, quick = false } = {}) => {
      land();
      landed = onLand;
      const fresh = home === null;
      home = slot;
      if (motion.quiet) {
        halt();
        return;
      }
      const to = place(slot);
      const from = { x: pose.x, y: pose.y, r: flight ? to.r : pose.r };
      const above = scrollY - 120;
      const below = scrollY + innerHeight + 120;
      const lost = fresh || from.y < above || from.y > below;
      if (lost) {
        from.x = to.x + (to.x > innerWidth / 2 ? -1 : 1) * innerWidth * 0.12;
        from.y = !fresh && from.y > below ? below : above;
        from.r = to.r;
      }
      const far = Math.hypot(to.x - from.x, to.y - from.y);
      const hop = quick && !lost;
      const pull = hop ? STEP : PULL;
      const rise = toss ? innerHeight * 0.42 : clamp(far * 0.3, to.r * (quick ? 1.5 : 2.4), 260);
      const dropping = from.y < above + 40;
      const highest = Math.min(from.y, to.y) - rise;
      const apex = dropping ? from.y : Math.max(highest, Math.min(from.y, scrollY + to.r));
      const up = Math.sqrt((2 * Math.max(from.y - apex, 0)) / pull);
      const down = Math.sqrt((2 * Math.max(to.y - apex, 1)) / pull);
      flight = {
        from,
        to,
        apex,
        up,
        down,
        way: to.x < from.x ? -1 : 1,
        spins: toss ? 3 : Math.max(1, Math.round((up + down) * 1.6)),
        high: hop ? 0.22 : clamp((up + down) / 0.7, 0.3, 1),
        pull,
        start: performance.now(),
      };
      wake();
    },
  };
}

function walking(coin, heading, motion) {
  const steps = heading.flatMap(({ slot, parts }) =>
    parts.map((part) => ({ slot: part, parts, rest: part === slot })),
  );
  const homeAt = steps.findIndex(({ rest }) => rest);
  if (homeAt < 0) throw new Error("hero walk has no rest slot");
  let at = -1;
  let trip = 0;
  let timer = 0;
  let first = true;

  const stopTimer = () => {
    if (timer) clearTimeout(timer);
    timer = 0;
  };
  const strike = () => {
    for (const { slot } of steps) slot.classList.remove("blank");
    first = false;
  };
  const go = (mine) => {
    if (mine !== trip) return;
    const next = (at + 1) % steps.length;
    const around = next === 0 && at > 0;
    at = next;
    const { slot, parts, rest } = steps[at];
    const onLand = () => {
      slot.classList.remove("blank");
      if (mine !== trip) return;
      if (at === steps.length - 1) first = false;
      if (rest && !first) wait(mine);
      else go(mine);
    };
    coin.send({ slot, parts, light: first || !rest }, { quick: !around, onLand });
  };
  const wait = (mine) => {
    stopTimer();
    timer = setTimeout(() => {
      timer = 0;
      if (mine !== trip) return;
      if (document.hidden) wait(mine);
      else go(mine);
    }, REST_FOR);
  };

  if (!motion.quiet) for (const { slot } of steps) slot.classList.add("blank");
  return {
    start: () => {
      trip += 1;
      stopTimer();
      if (motion.quiet) {
        strike();
        at = homeAt;
        coin.halt(steps[homeAt]);
        return;
      }
      if (!first) at = homeAt - 1;
      go(trip);
    },
    pause: () => {
      trip += 1;
      stopTimer();
      strike();
      at = homeAt;
      coin.halt(steps[homeAt]);
    },
    resume: () => {
      if (motion.quiet) return;
      trip += 1;
      stopTimer();
      strike();
      if (at < 0) at = homeAt;
      go(trip);
    },
    leave: () => {
      trip += 1;
      stopTimer();
      strike();
    },
    hurry: () => {
      if (first || coin.busy || motion.quiet) return;
      trip += 1;
      stopTimer();
      go(trip);
    },
  };
}

function follow(coin, stops, hero, toggle, motion) {
  const walk = walking(coin, stops[0].slots, motion);
  const tillStop = stops.find((item) => item.till);
  const events = new AbortController();
  let current = null;
  let placed = null;
  let queued = 0;
  let active = true;
  let wasQuiet = motion.quiet;

  const syncRoot = () => {
    if (motion.quiet) document.documentElement.dataset.motion = "paused";
    else delete document.documentElement.dataset.motion;
  };
  const syncToggle = () => {
    if (!toggle) return;
    toggle.hidden = !active || calm.matches;
    toggle.setAttribute("aria-pressed", String(motion.paused));
    const label = toggle.querySelector(".motion-label") ?? toggle;
    label.textContent = motion.paused ? TOGGLE_LABEL.paused : TOGGLE_LABEL.playing;
  };
  const syncMotion = () => {
    syncToggle();
    syncRoot();
    const nowQuiet = motion.quiet;
    if (nowQuiet === wasQuiet) return;
    wasQuiet = nowQuiet;
    document.documentElement.dispatchEvent(
      new CustomEvent("motionchange", {
        bubbles: true,
        detail: { paused: nowQuiet },
      }),
    );
    if (nowQuiet) {
      if (placed === stops[0]) {
        walk.pause();
      } else {
        walk.leave();
        coin.halt();
      }
    } else if (placed === stops[0]) {
      walk.resume();
    }
  };

  const focused = () => {
    if (!tillStop || !tillStop.till.contains(document.activeElement)) return false;
    const box = tillStop.till.getBoundingClientRect();
    return box.bottom > 0 && box.top < innerHeight;
  };
  const wanted = () => {
    if (scrollY + innerHeight >= document.documentElement.scrollHeight - 4) return stops.at(-1);
    const line = innerHeight * 0.64;
    return stops.findLast(({ trigger }) => trigger.getBoundingClientRect().top < line);
  };
  const visit = (next) => {
    if (!active || next === current) return;
    current = next;
    if (current === stops[0]) {
      placed = current;
      walk.start();
      return;
    }
    walk.leave();
    if (current.till) {
      if (placed === current) return;
      current.till.dispatchEvent(new CustomEvent("arrive"));
      return;
    }
    placed = current;
    coin.send(current.slots[0]);
  };
  const look = () => {
    queued = 0;
    if (!active) return;
    if (placed === tillStop && focused()) return;
    visit(wanted() ?? stops[0]);
  };
  const soon = () => {
    if (!active || queued) return;
    queued = requestAnimationFrame(look);
  };
  const pay = tillStop
    ? (side, options) => {
        if (!active) return;
        if (side !== 0 && side !== 1) throw new RangeError(`invalid till side: ${side}`);
        walk.leave();
        placed = tillStop;
        coin.send(tillStop.slots[side], options);
      }
    : null;

  const resize = new ResizeObserver(() => {
    coin.settle();
    soon();
  });
  const stop = () => {
    if (!active) return;
    active = false;
    if (queued) cancelAnimationFrame(queued);
    queued = 0;
    events.abort();
    resize.disconnect();
    syncToggle();
    walk.leave();
    coin.stop();
  };

  try {
    if (tillStop) tillStop.till.dispatchEvent(new CustomEvent("ready", { detail: pay }));
    if (focused()) visit(tillStop);
    else look();
    syncRoot();
    syncToggle();
  } catch (error) {
    stop();
    throw error;
  }

  const { signal } = events;
  tillStop?.till.addEventListener("focusin", () => visit(tillStop), { signal });
  addEventListener("scroll", soon, { passive: true, signal });
  resize.observe(document.body);
  hero.addEventListener(
    "pointerdown",
    (event) => {
      if (placed === stops[0] && !event.target.closest("a, button")) walk.hurry();
    },
    { signal },
  );
  addEventListener(
    "pointermove",
    (event) => {
      if (event.pointerType !== "mouse" || motion.quiet) return;
      coin.tilt(
        (event.clientX / innerWidth - 0.5) * 0.9,
        (event.clientY / innerHeight - 0.5) * 0.7,
      );
    },
    { passive: true, signal },
  );
  if (toggle) {
    toggle.addEventListener(
      "click",
      () => {
        if (calm.matches) return;
        motion.toggle();
        syncMotion();
      },
      { signal },
    );
  }
  calm.addEventListener("change", syncMotion, { signal });
  return stop;
}

async function mint() {
  const root = document.documentElement;
  const hero = document.querySelector(".hero");
  const till = document.getElementById("till");
  const toggle = document.getElementById("coin-toggle");
  const headings = [...document.querySelectorAll("[data-coin]")];
  if (!hero || headings.length === 0) return;
  await document.fonts.load('100px "Abril Fatface"', "1sat");

  const density = Math.min(devicePixelRatio || 1, 2);
  const sheet = () => {
    const canvas = document.createElement("canvas");
    canvas.className = "coin";
    canvas.setAttribute("aria-hidden", "true");
    canvas.width = SPAN * density;
    canvas.height = SPAN * density;
    return canvas;
  };
  let canvas = sheet();
  let paint = minted(canvas, density);
  if (!paint) {
    canvas = sheet();
    paint = drawn(canvas, density);
  }
  if (!paint) return;

  let paused = false;
  const motion = {
    get paused() {
      return paused;
    },
    get quiet() {
      return calm.matches || paused;
    },
    toggle() {
      paused = !paused;
    },
  };
  const coin = throwing(paint, canvas, motion);
  const stops = headings.map((heading) => {
    if (heading === till) {
      const slots = [...till.querySelectorAll(".socket")].map((slot) => ({ slot }));
      if (slots.length !== 2) {
        throw new Error(`expected 2 sockets in #till, got ${slots.length}`);
      }
      return { slots, trigger: till, till };
    }
    heading.setAttribute("aria-label", heading.textContent.replace(/\s+/g, " ").trim());
    const slots = heading.dataset.coin.split(" ").map((word) => letters(heading, word));
    return { slots, trigger: slots[0].slot };
  });
  const stage = document.createElement("div");
  stage.className = "stage";
  stage.append(canvas);
  document.body.append(stage);
  root.classList.add("coined");
  const stop = follow(coin, stops, hero, toggle, motion);
  canvas.addEventListener(
    "webglcontextlost",
    () => {
      stop();
      stage.remove();
      root.classList.remove("coined");
      till?.dispatchEvent(new CustomEvent("unready"));
    },
    { once: true },
  );
}

mint().catch((error) => {
  document.documentElement.classList.remove("coined");
  document.querySelector(".stage")?.remove();
  const toggle = document.getElementById("coin-toggle");
  if (toggle) toggle.hidden = true;
  document.getElementById("till")?.dispatchEvent(new CustomEvent("unready"));
  console.error(error);
});
