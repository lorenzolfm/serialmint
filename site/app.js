{
  const $ = (q) => document.querySelector(q),
    $$ = (q) => [...document.querySelectorAll(q)];
  const root = document.documentElement;
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
  const mix = (a, b, k) => a + (b - a) * k;
  const span = (x, a, b) => clamp((x - a) / (b - a));
  const ease = (k) => k * k * (3 - 2 * k);

  const feedbackMs = 1800,
    status = $("#status");
  let statusTimer = 0;
  const announceStatus = (message) => {
    clearTimeout(statusTimer);
    status.textContent = "";
    statusTimer = setTimeout(() => {
      status.textContent = message;
      statusTimer = setTimeout(() => {
        status.textContent = "";
      }, feedbackMs);
    }, 50);
  };

  for (const button of $$(".cmd button")) {
    let reset = 0;
    button.addEventListener("click", async () => {
      const code = button.parentElement.querySelector("code");
      let said = "Copied";
      try {
        await navigator.clipboard.writeText(code.textContent);
      } catch {
        getSelection().selectAllChildren(code);
        said = "Selected";
      }
      button.textContent = said;
      announceStatus(
        said === "Copied" ? "Copied to the clipboard" : "Selected, copy it with your keyboard",
      );
      clearTimeout(reset);
      reset = setTimeout(() => {
        button.textContent = "Copy";
      }, feedbackMs);
    });
  }

  const breakers = $$("[data-breaker]"),
    answer = $("#answer");
  const answerWith = (off) => {
    const refusals = [
      off[0] && '{"detail":"minting is disabled","code":20003}',
      off[1] && '{"detail":"melting is disabled","code":20010}',
    ].filter(Boolean);
    return refusals.length
      ? `A wallet asking for a quote gets ${refusals.join(" or ")}`
      : "A wallet asking for a quote gets one.";
  };
  answer.parentElement.dataset.room = answerWith([true, true]);
  for (const breaker of breakers) {
    breaker.addEventListener("click", () => {
      breaker.setAttribute("aria-checked", String(breaker.getAttribute("aria-checked") !== "true"));
      const off = breakers.map((b) => b.getAttribute("aria-checked") === "false");
      $("#mint-out").textContent = off[0];
      $("#melt-out").textContent = off[1];
      answer.textContent = answerWith(off);
    });
  }

  const P = 2n ** 256n - 2n ** 32n - 977n;
  const mod = (a) => ((a % P) + P) % P;
  const invert = (a) => {
    let [r, s, x, y] = [P, mod(a), 0n, 1n];
    while (s) {
      const q = r / s;
      [r, s, x, y] = [s, r - q * s, y, x - q * y];
    }
    return mod(x);
  };
  const power = (base, exponent) => {
    let result = 1n;
    for (let b = base, e = exponent; e; e >>= 1n) {
      if (e & 1n) result = mod(result * b);
      b = mod(b * b);
    }
    return result;
  };
  const add = (a, b) => {
    if (!a) return b;
    if (!b) return a;
    if (a[0] === b[0] && a[1] !== b[1]) return null;
    const m =
      a[0] === b[0]
        ? mod(3n * a[0] * a[0] * invert(2n * a[1]))
        : mod((b[1] - a[1]) * invert(b[0] - a[0]));
    const x = mod(m * m - a[0] - b[0]);
    return [x, mod(m * (a[0] - x) - a[1])];
  };
  const times = (scalar, point) => {
    let result = null;
    for (let k = scalar, p = point; k; k >>= 1n) {
      if (k & 1n) result = add(result, p);
      p = add(p, p);
    }
    return result;
  };
  const decode = (hex) => {
    const x = BigInt(`0x${hex.slice(2)}`),
      y = power(mod(x * x * x + 7n), (P + 1n) / 4n);
    return [x, (y & 1n) === BigInt(Number(hex.slice(0, 2)) - 2) ? y : P - y];
  };
  const encode = ([x, y]) => (y & 1n ? "03" : "02") + x.toString(16).padStart(64, "0");

  const gave = $("#gave"),
    note = $("#labnote"),
    room = note.closest(".room"),
    resealed =
      "New envelope, new signature, same coin. Your browser just worked it out on the real curve.";
  room.dataset.room = room.textContent.replace(note.textContent, resealed);
  let coinPoint = null,
    mintKey = null,
    rolling = 0;
  $("#reseal").addEventListener("click", () => {
    coinPoint ??= decode($("#came").textContent);
    mintKey ??= decode("03139f288330098a85f9748130ac0c9cc59c2ed6e314d19c76f8ac54b536cf3cf8");
    const envelope = crypto
      .getRandomValues(new Uint8Array(32))
      .reduce((sum, byte) => sum * 256n + BigInt(byte), 0n);
    const signed = encode(add(coinPoint, times(envelope, mintKey)));
    note.textContent = resealed;
    announceStatus(resealed);
    clearInterval(rolling);
    if (still.matches) {
      gave.textContent = signed;
      return;
    }
    let shown = 0;
    rolling = setInterval(() => {
      shown += 6;
      const rest = [...crypto.getRandomValues(new Uint8Array(66))]
        .map((byte) => (byte & 15).toString(16))
        .join("");
      gave.textContent = signed.slice(0, shown) + rest.slice(Math.min(shown, 66));
      if (shown >= 66) clearInterval(rolling);
    }, 40);
  });

  if (root.classList.contains("live")) {
    const track = (p, frames) => {
      let i = 0;
      while (i < frames.length - 2 && p > frames[i + 1][0]) i++;
      const a = frames[i],
        b = frames[i + 1],
        k = ease(span(p, a[0], b[0]));
      return a.slice(1).map((v, n) => mix(v, b[n + 1], k));
    };
    const slide = (el, offset) => {
      el.style.setProperty("--slide", offset);
      el.style.pointerEvents = Math.abs(offset) >= 1 ? "none" : "auto";
    };
    const SPINS = [
      [1, 1],
      [-0.8, 1.02],
      [1.7, 0.98],
    ];
    const spin = (rose, turn, grow = 1) => {
      [...rose.children].forEach((el, i) => {
        const [pace, size] = SPINS[i];
        el.style.transform = `rotate(${turn * pace}deg) scale(${grow * size})`;
      });
    };
    let lay = {},
      W = 0,
      H = 0,
      u = 0,
      narrow = false,
      queued = false;

    const hero = { sun: $("#sun"), open: $(".open"), under: $(".under"), rose: $(".hero .rose") };
    const strip = $(".strip"),
      paid = $("#paid");
    const rig = $(".rig"),
      machines = $$(".machine"),
      fore = $(".fore"),
      shaft = $(".shaft"),
      thread = $(".thread"),
      shock = $(".shock");
    const env = $(".env"),
      slip = $(".slip"),
      copy = $(".copy"),
      flap = $(".flap"),
      lining = $(".lining"),
      outer = $(".outer"),
      seal = $(".seal"),
      out = $(".out"),
      born = $("#born");
    const shells = [$(".env .back"), $(".env .front"), out],
      acts = $$(".acts li"),
      digits = $(".slip .serial");
    const amount = $("#amount"),
      coins = $$(".coins li");
    const roller = $(".roller"),
      road = $(".road"),
      stops = $$(".stop"),
      hands = $(".hands .stage");
    const [one, two] = $$(".act"),
      spent = $("#spent");
    const truth = $(".truth"),
      set = $(".set"),
      farewell = $("footer .rose");

    const scenes = {
      hero(p) {
        const [y, s, rx] = track(p, [
          [0, narrow ? 0.42 : 0.43, 1, 10],
          [0.62, -0.05, narrow ? 0.92 : 0.84, 0],
          [1, -0.05, narrow ? 0.92 : 0.84, 0],
        ]);
        const turn = 540 * ease(span(p, 0.04, 0.72)) - 14 * (1 - span(p, 0, 0.2));
        const facing = `rotateX(${rx}deg) rotateY(${turn}deg)`;
        hero.sun.style.transform = `translateY(${y * H}px) ${facing} scale(${s})`;
        hero.sun.classList.toggle("flat", p > 0.73);
        hero.open.style.transform = `translateY(${-H * 0.75 * span(p, 0.02, 0.56) ** 1.3}px)`;
        slide(hero.under, 1 - span(p, 0.68, 0.8));
        spin(hero.rose, p * 34, 1 + 0.12 * p);
      },
      invoice(p, q) {
        strip.style.transform = `translateX(${mix(W * 0.9, -lay.strip * 0.62, q)}px)`;
        const k = span(p, 0.5, 0.62);
        paid.style.opacity = span(p, 0.5, 0.54);
        paid.style.transform = `rotate(-9deg) scale(${mix(2.6, 1, k * k * k)})`;
      },
      press(p) {
        const at = [
          [-1, 0.13],
          [0.155, 0.29],
          [0.315, 0.595],
          [0.605, 0.79],
          [0.8, 2],
        ];
        acts.forEach((el, i) => {
          const come = span(p, at[i][0], at[i][0] + 0.018),
            go = span(p, at[i][1] - 0.014, at[i][1]);
          slide(el, 1 - come - go);
        });
        digits.style.clipPath = `inset(0 0 ${100 - Math.ceil(span(p, 0.005, 0.1) * 4) * 25}% 0)`;
        const [shell, inner] = track(p, [
          [0.13, 620, 0],
          [0.17, 620, -30],
          [0.205, 130, -120],
          [0.235, 110, -120],
          [0.265, 0, 0],
          [0.67, 0, 0],
          [0.7, 0, 0],
          [0.75, 60, -210],
          [0.8, 760, 0],
          [1, 760, 0],
        ]);
        for (const el of shells) el.style.transform = `translateY(${shell * u}px)`;
        const edge = 90 * span(p, 0.81, 0.845),
          near = mix(0.98, 1.05, span(p, 0.75, 0.8));
        slip.style.transform = `translateY(${inner * u}px) rotateY(${edge}deg) scale(${near})`;
        slip.style.visibility = p > 0.845 ? "hidden" : "visible";
        const lid = p < 0.5 ? span(p, 0.265, 0.295) : 1 - span(p, 0.665, 0.7),
          shut = mix(-1, 1, ease(lid));
        flap.style.transform = `translateY(${shell * u}px) scaleY(${shut})`;
        flap.style.zIndex = shut > 0 ? 3 : 0;
        lining.style.opacity = shut > 0 ? 0 : 1;
        outer.style.opacity = shut > 0 ? 1 : 0;
        const [ey, tilt, es] = track(p, [
          [0.315, -20, 0, 1.5],
          [0.4, 176, 68, 0.95],
          [0.6, 176, 68, 0.95],
          [0.665, -20, 0, 1.5],
          [1, -20, 0, 1.5],
        ]);
        env.style.transform = `translateY(${ey * u}px) rotateX(${tilt}deg) scale(${es})`;
        const [my] = track(p, [
          [0.3, 900],
          [0.385, 0],
          [0.595, 0],
          [0.665, 900],
          [1, 900],
        ]);
        const fall = span(p, 0.425, 0.5) ** 3 * (1 - ease(span(p, 0.55, 0.6)));
        const bump =
          p > 0.5 && p < 0.535
            ? Math.sin(((p - 0.5) / 0.035) * Math.PI * 3) * (1 - (p - 0.5) / 0.035) * 9
            : 0;
        for (const el of machines) {
          el.style.transform = `translateY(${(my + bump) * u}px)`;
          el.style.visibility = my > 890 ? "hidden" : "visible";
        }
        shaft.style.transform = `translateY(${fall * 250 * u}px)`;
        fore.style.zIndex = p > 0.41 && p < 0.6 ? 2 : 0;
        thread.setAttribute("transform", `translate(0 ${-260 + ((fall * 250) % 15) * -1})`);
        const wave = span(p, 0.5, 0.585);
        shock.style.opacity = wave > 0 ? (1 - wave) * 0.9 : 0;
        const spread = `scale(${0.5 + wave * 1.9},${0.2 + wave * 0.62})`;
        shock.style.transform = `${spread} rotate(${wave * 20}deg)`;
        const sealed = p > 0.552;
        seal.style.opacity = sealed ? 1 - span(p, 0.665, 0.672) : 0;
        copy.style.opacity = p > 0.6 ? 1 : 0;
        digits.style.opacity = p > 0.6 ? 0.34 : 1;
        const coin = span(p, 0.845, 0.93);
        born.style.visibility = p > 0.845 ? "visible" : "hidden";
        const face = mix(-90, 0, 1 - (1 - coin) ** 3);
        born.style.transform = `rotateY(${face}deg) scale(${mix(0.6, 1, ease(coin))})`;
      },
      purse(p) {
        const value =
          p > 0.86 ? 1000 : Math.max(1, Math.round(Math.exp(Math.log(1000) * span(p, 0.02, 0.86))));
        amount.textContent = value;
        for (const li of coins) li.classList.toggle("on", (value & Number(li.dataset.v)) !== 0);
      },
      hands(p) {
        const { g, R, top, last } = lay,
          k = (Math.PI * 2) / 1200,
          A = 70;
        const world = mix(120, 3300 + (last / 2 + R + 44) / g, p),
          x = world * g,
          screen = mix(0.12 * W, Math.max(0.62 * W, last + R + 62), p);
        const cam = clamp(x - screen, 0, 4800 * g - W),
          slope = -A * k * Math.cos(world * k),
          n = Math.hypot(1, slope);
        const y = (A + 40 - A * Math.sin(world * k)) * g;
        road.style.transform = `translateX(${-cam}px)`;
        const left = x - cam + (slope / n) * R - R,
          drop = top + y - R / n - R;
        roller.style.transform = `translate(${left}px,${drop}px) rotate(${x / R}rad)`;
        stops.forEach((el, i) => {
          el.style.opacity = span(world, 930 + i * 1200, 1200 + i * 1200);
        });
      },
      again(p) {
        const go = span(p, 0.5, 0.6);
        slide(one, -span(go, 0, 0.5));
        slide(two, 1 - span(go, 0.5, 1));
        const k = span(p, 0.74, 0.82);
        spent.style.opacity = span(p, 0.74, 0.765) * 0.95;
        spent.style.transform = `rotate(-11deg) scale(${mix(2.6, 1, k ** 3)})`;
      },
    };

    const short = matchMedia("(max-height: 560px)"),
      shortAgain = matchMedia("(max-height: 760px)");
    const invoiceSay = $(".invoice .say"),
      purseSay = $(".purse .say"),
      coinsList = $(".coins"),
      handsSay = $(".hands .say");
    const need = {
      hero: () => Math.max(84 + hero.open.offsetHeight, hero.under.offsetHeight + H * 0.05),
      invoice: () => H * 0.13 + invoiceSay.offsetHeight,
      press: () => H * (narrow ? 0.07 : 0.08) + Math.max(...acts.map((el) => el.offsetHeight)),
      purse: () =>
        H * (narrow ? 0.07 : 0.08) +
        (coinsList.getBoundingClientRect().bottom - purseSay.getBoundingClientRect().top),
      hands: () => H * (narrow ? 0.07 : 0.09) + handsSay.offsetHeight,
      again: () => Math.max(one.offsetHeight, two.offsetHeight),
    };
    const clear = {
      hero() {
        hero.sun.style.transform = "";
        hero.sun.classList.remove("flat");
        hero.open.style.transform = "";
        hero.under.style.removeProperty("--slide");
        hero.under.style.pointerEvents = "";
        for (const el of hero.rose.children) el.style.transform = "";
      },
      invoice() {
        strip.style.transform = "";
        paid.style.opacity = "";
        paid.style.transform = "";
      },
      press() {
        for (const el of acts) {
          el.style.removeProperty("--slide");
          el.style.pointerEvents = "";
        }
        digits.style.clipPath = "";
        digits.style.opacity = "";
        for (const el of shells) el.style.transform = "";
        slip.style.transform = "";
        slip.style.visibility = "";
        flap.style.transform = "";
        flap.style.zIndex = "";
        lining.style.opacity = "";
        outer.style.opacity = "";
        env.style.transform = "";
        for (const el of machines) {
          el.style.transform = "";
          el.style.visibility = "";
        }
        shaft.style.transform = "";
        fore.style.zIndex = "";
        thread.setAttribute("transform", "translate(0 -260)");
        shock.style.opacity = "";
        shock.style.transform = "";
        seal.style.opacity = "";
        copy.style.opacity = "";
        born.style.visibility = "";
        born.style.transform = "";
      },
      purse() {},
      hands() {
        road.style.transform = "";
        roller.style.transform = "";
        for (const el of stops) el.style.opacity = "";
      },
      again() {
        for (const el of [one, two]) {
          el.style.removeProperty("--slide");
          el.style.pointerEvents = "";
        }
        spent.style.opacity = "";
        spent.style.transform = "";
      },
    };
    const pins = $$(".pin").map((el) => ({
      el,
      name: el.dataset.pin,
      draw: scenes[el.dataset.pin],
      flow: false,
      top: 0,
      run: 1,
      last: -9,
    }));
    const measure = () => {
      const y = scrollY;
      const place = (el) => {
        const { top, height } = el.getBoundingClientRect();
        return { top: top + y, height };
      };
      W = innerWidth;
      H = innerHeight;
      narrow = W <= 700;
      for (const pin of pins) {
        const height = need[pin.name]();
        const forced = short.matches || (pin.name === "again" && shortAgain.matches);
        const flow = forced || (pin.flow ? height > H - 48 : height > H - 16);
        pin.el.classList.toggle("flow", flow);
        if (flow && !pin.flow) clear[pin.name]();
        pin.flow = flow;
      }
      u = rig.offsetWidth / 1200;
      hands.style.setProperty("--r2", `${Math.round(Math.min(W, H) * (narrow ? 0.34 : 0.22))}px`);
      lay = {
        g: road.offsetHeight / 560,
        R: roller.offsetWidth / 2,
        top: road.offsetTop,
        last: stops[2].offsetWidth,
        strip: strip.offsetWidth,
        truth: place(truth),
        footer: place(set.parentElement),
      };
      for (const pin of pins) {
        pin.top = place(pin.el).top;
        pin.run = Math.max(1, pin.el.offsetHeight - H);
        pin.last = -9;
      }
      draw();
    };
    const draw = () => {
      queued = false;
      const y = scrollY;
      for (const pin of pins) {
        if (pin.flow) continue;
        const from = (y - pin.top) / pin.run,
          enter = clamp((y - pin.top + H) / (pin.run + 2 * H));
        if (enter !== pin.last) {
          pin.last = enter;
          pin.draw(clamp(from), enter);
        }
      }
      const truthTop = lay.truth.top - y;
      if (truthTop < H && truthTop + lay.truth.height > 0) {
        spin(truth.firstElementChild, ((H - truthTop) / H) * 22);
      }
      const footerTop = lay.footer.top - y;
      if (footerTop < H) {
        const k = span(H - footerTop, 0, lay.footer.height);
        set.style.transform = `translateY(${(1 - ease(k)) * 46}%) rotate(${(1 - k) * -26}deg)`;
        spin(farewell, k * 24);
      }
    };
    const ask = () => {
      if (!queued) {
        queued = true;
        requestAnimationFrame(draw);
      }
    };
    let resizing = false;
    const scheduleMeasure = () => {
      if (!resizing) {
        resizing = true;
        requestAnimationFrame(() => {
          resizing = false;
          measure();
        });
      }
    };
    if (typeof ResizeObserver === "function") {
      const ro = new ResizeObserver(scheduleMeasure);
      const observed = [
        root,
        document.body,
        hero.open,
        hero.under,
        invoiceSay,
        ...acts,
        purseSay,
        amount.parentElement,
        coinsList,
        handsSay,
        one,
        two,
      ];
      for (const el of observed) ro.observe(el);
    }
    one.addEventListener("focusin", ({ target }) => {
      const againPin = pins.at(-1);
      const moved = Number(one.style.getPropertyValue("--slide")) !== 0;
      if (!againPin.flow && moved && target.matches(":focus-visible"))
        scrollTo({ top: againPin.top + againPin.run * 0.25 });
    });
    addEventListener("scroll", ask, { passive: true });
    addEventListener("resize", measure);
    addEventListener("load", measure);
    short.addEventListener("change", measure);
    shortAgain.addEventListener("change", measure);
    document.fonts?.ready.then(measure);
    still.addEventListener("change", () => location.reload());
    measure();
  }
}
