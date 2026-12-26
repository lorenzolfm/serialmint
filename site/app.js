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

  const replies = $$("[data-reply]"),
    signed = replies[0].textContent,
    refused = replies[1].textContent,
    note = $("#labnote"),
    noteRoom = note.closest(".room"),
    names = ["A", "B"];
  const verdict = (winner) =>
    `Wallet ${names[winner]} got there first. Wallet ${names[1 - winner]} is told why it didn’t.`;
  for (const reply of replies) reply.parentElement.dataset.room = refused;
  noteRoom.dataset.room = noteRoom.textContent;
  let racing = 0;
  $("#race").addEventListener("click", () => {
    const winner = crypto.getRandomValues(new Uint8Array(1))[0] & 1;
    const show = (wallet) => {
      replies[wallet].textContent = wallet === winner ? signed : refused;
    };
    const finish = () => {
      show(1 - winner);
      note.textContent = verdict(winner);
      announceStatus(verdict(winner));
    };
    clearTimeout(racing);
    if (still.matches) {
      show(winner);
      finish();
      return;
    }
    for (const reply of replies) reply.textContent = "…";
    racing = setTimeout(() => {
      show(winner);
      racing = setTimeout(finish, 350);
    }, 450);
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
      narrow = false;

    const hero = { sun: $("#sun"), open: $(".open"), under: $(".under"), rose: $(".hero .rose") };
    const strip = $(".strip"),
      always = $("#always"),
      isolationSay = $(".isolation .say");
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
    const clock = $("#clock"),
      noon = 12 * 3600,
      clockFrom = noon - 90,
      struckFor = 4,
      jobs = $$(".roster li"),
      coins = $$(".coins li"),
      roster = $(".roster"),
      cronsSay = $(".crons .say");
    const roller = $(".roller"),
      road = $(".road"),
      stops = $$(".stop"),
      postgres = $(".postgres .stage"),
      postgresSay = $(".postgres .say");
    const [one, two] = $$(".act"),
      inhouse = $("#inhouse");
    const truth = $(".truth"),
      set = $(".set"),
      footer = set.parentElement,
      farewell = $("footer .rose");

    const tell = (seconds) => {
      clock.textContent = [seconds / 3600, (seconds / 60) % 60, seconds % 60]
        .map((part) => String(Math.floor(part)).padStart(2, "0"))
        .join(":");
      coins.forEach((coin, i) => {
        const struck = seconds % Number(coin.dataset.every) < struckFor;
        coin.classList.toggle("on", struck);
        jobs[i].classList.toggle("on", struck);
      });
    };
    const scenes = {
      hero(p) {
        const [y, s, rx] = track(p, [
          [0, lay.dawn, 1, 10],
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
      isolation(p, q) {
        strip.style.transform = `translateX(${mix(lay.strip, 0, span(q, 0, 0.54))}px)`;
        const k = span(p, 0.5, 0.62);
        always.style.opacity = span(p, 0.5, 0.54);
        always.style.transform = `rotate(-9deg) scale(${mix(2.6, 1, k * k * k)})`;
      },
      outbox(p) {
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
        const written = Math.ceil(span(p, 0.005, 0.1) * 3) / 3;
        digits.style.clipPath = `inset(0 0 ${100 - written * 100}% 0)`;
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
        thread.style.transform = `translateY(${-260 - ((fall * 250) % 15)}px)`;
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
      crons(p) {
        tell(Math.floor(mix(clockFrom, noon, span(p, 0.02, 0.86))));
      },
      postgres(p) {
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
      verdict(p) {
        const go = span(p, 0.5, 0.6);
        slide(one, -span(go, 0, 0.5));
        slide(two, 1 - span(go, 0.5, 1));
        const k = span(p, 0.74, 0.82);
        inhouse.style.opacity = span(p, 0.74, 0.765) * 0.95;
        inhouse.style.transform = `rotate(-11deg) scale(${mix(2.6, 1, k ** 3)})`;
      },
    };

    const tall = matchMedia("(min-height: 561px)"),
      taller = matchMedia("(min-height: 761px)"),
      upright = matchMedia("(max-width: 1000px) and (orientation: portrait)");
    const rollerAcross = () => Math.round(Math.min(W, H) * (narrow ? 0.3 : 0.22));
    const taleEnd = () => hero.open.offsetTop + hero.open.offsetHeight - 22;
    const highest = (els) => Math.max(...els.map((el) => el.offsetHeight));
    const fits = {
      hero: (room) =>
        taleEnd() <= room * 0.8 && room * 0.05 + hero.under.offsetHeight <= room - 16,
      isolation: (room) =>
        room * 0.13 + isolationSay.offsetHeight <= room * 0.66 - strip.offsetHeight,
      outbox: (room) => room * (narrow ? 0.07 : 0.08) + highest(acts) <= room - 756 * u + 8,
      crons(room) {
        const { top } = cronsSay.getBoundingClientRect(),
          { bottom } = roster.getBoundingClientRect();
        return room * (narrow ? 0.07 : 0.08) + bottom - top <= room - 16;
      },
      postgres(room) {
        const crest = ((upright.matches ? 410 : 330) * road.offsetHeight) / 560;
        const said = room * (narrow ? 0.07 : 0.09) + postgresSay.offsetHeight;
        return said <= room - crest - rollerAcross();
      },
      verdict: (room) => highest([one, two]) <= room - 16,
    };
    const unpin = (pin) => {
      for (const el of pin.el.querySelectorAll("[style]")) el.removeAttribute("style");
      if (pin.el.contains(hero.sun)) hero.sun.classList.remove("flat");
      if (pin.el.contains(clock)) tell(noon);
    };
    const pins = $$(".pin").map((el) => ({
      el,
      draw: scenes[el.dataset.pin],
      fits: fits[el.dataset.pin],
      tall: el.dataset.pin === "verdict" ? taller : tall,
      flow: false,
      top: 0,
      run: 1,
      last: -9,
    }));
    const measure = () => {
      const place = (el) => {
        const { top, height } = el.getBoundingClientRect();
        return { top: top + scrollY, height };
      };
      W = innerWidth;
      H = innerHeight;
      narrow = W <= 700;
      u = rig.offsetWidth / 1200;
      const room = Number.parseFloat(getComputedStyle(footer).minHeight);
      const flows = pins.map((pin) => !pin.tall.matches || !pin.fits(room));
      pins.forEach((pin, i) => {
        pin.el.classList.toggle("flow", flows[i]);
        if (flows[i] && !pin.flow) unpin(pin);
        pin.flow = flows[i];
      });
      postgres.style.setProperty("--r2", `${rollerAcross()}px`);
      const clear = taleEnd() + hero.sun.offsetWidth / 2 - room / 2;
      lay = {
        dawn: Math.max(narrow ? 0.42 : 0.43, clear / H),
        g: road.offsetHeight / 560,
        R: roller.offsetWidth / 2,
        top: road.offsetTop,
        last: stops[2].offsetWidth,
        strip: strip.firstElementChild.offsetWidth + W * 0.4,
        truth: place(truth),
        footer: place(footer),
      };
      for (const pin of pins) {
        pin.top = place(pin.el).top;
        pin.run = Math.max(1, pin.el.offsetHeight - H);
        pin.last = -9;
      }
      draw();
    };
    const draw = () => {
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
    const perFrame = (run) => {
      let queued = false;
      return () => {
        if (queued) return;
        queued = true;
        requestAnimationFrame(() => {
          queued = false;
          run();
        });
      };
    };
    const resized = new ResizeObserver(perFrame(measure));
    const copies = [hero.open, hero.under, isolationSay, ...acts, cronsSay, postgresSay, one, two];
    for (const el of [document.body, ...copies, clock, roster]) resized.observe(el);
    one.addEventListener("focusin", ({ target }) => {
      const verdictPin = pins.find((pin) => pin.el.contains(one));
      const moved = Number(one.style.getPropertyValue("--slide")) !== 0;
      if (!verdictPin.flow && moved && target.matches(":focus-visible"))
        scrollTo({ top: verdictPin.top + verdictPin.run * 0.25 });
    });
    addEventListener("scroll", perFrame(draw), { passive: true });
    addEventListener("resize", measure);
    addEventListener("load", measure);
    document.fonts?.ready.then(measure);
    still.addEventListener("change", () => location.reload());
    measure();
  }
}
