(() => {
  const THEMES = Object.freeze({
    DARK: "dark",
    LIGHT: "light",
  });
  const THEME_META = Object.freeze({
    [THEMES.DARK]: Object.freeze({ color: "#070706", buttonLabel: "Paper" }),
    [THEMES.LIGHT]: Object.freeze({ color: "#f6f1e7", buttonLabel: "Obsidian" }),
  });
  const THEME_STORAGE_KEY = "serialmint-theme";
  const THEME_COLOR_METAS_MAX = 4;
  const COPY_RESET_MS = 1800;
  const COPY_BUTTONS_MAX = 32;
  const TABLE_WRAPS_MAX = 16;
  const NAV_LINKS_MAX = 32;
  const MOBILE_DRAWER_SCROLL_CLOSE_PX = 24;
  const NUT_ITEMS_MAX = 64;
  const CHAPTER_COUNT = 5;
  const VAULT_COUNT = 4;
  const FOCUS_CLEARANCE_PX = 16;
  const COMPACT_LAYOUT_QUERY = "(max-width: 980px)";
  const VAULT_SCROLL_LOCK_MS = 1200;
  const VAULT_SCROLL_LOCK_REDUCED_MS = 250;
  const MANUAL_SCROLL_KEYS = Object.freeze([
    "ArrowUp",
    "ArrowDown",
    "PageUp",
    "PageDown",
    "Home",
    "End",
    " ",
  ]);
  const NUT_FILTERS = Object.freeze({
    ALL: "all",
    INFO: "info",
    CORE: "core",
  });
  const COPY_STATES = Object.freeze({
    IDLE: Object.freeze({ label: "Copy", announcement: "" }),
    COPIED: Object.freeze({ label: "Copied", announcement: "Command copied to clipboard." }),
    FAILED: Object.freeze({ label: "Failed", announcement: "Failed to copy command." }),
  });

  const CHAPTER_META = Object.freeze([
    Object.freeze({
      code: "CH.01 // MINT",
      nut: "NUT-04 · NUT-23",
      endpoint: "POST /v1/mint/quote/bolt11",
      detail: "OUTBOX LISTEN/NOTIFY · QUOTE UNPAID -> PAID",
      dotColor: "var(--brass)",
      anchorProgress: 0.13,
    }),
    Object.freeze({
      code: "CH.02 // BLIND",
      nut: "NUT-00 · BDHKE",
      endpoint: "WALLET: B_ = Y + r·G",
      detail: "SECRET x STAYS PRIVATE · MINT SEES 02a9f4…",
      dotColor: "var(--brass-bright)",
      anchorProgress: 0.33,
    }),
    Object.freeze({
      code: "CH.03 // SIGN & UNBLIND",
      nut: "NUT-04 · NUT-12 DLEQ",
      endpoint: "POST /v1/mint/bolt11",
      detail: "C_ = k·B_ + DLEQ(e,s) -> C = C_ - r·K (UNLINKABLE)",
      dotColor: "var(--mint)",
      anchorProgress: 0.57,
    }),
    Object.freeze({
      code: "CH.04 // SERIALIZABLE SWAP",
      nut: "NUT-03 · PG 18 SSI",
      endpoint: "POST /v1/swap",
      detail: "TX1 COMMIT (SPENT) · TX2 RACE -> SQLSTATE 40001 ABORT",
      dotColor: "var(--vermilion)",
      anchorProgress: 0.72,
    }),
    Object.freeze({
      code: "CH.05 // MELT & CHANGE",
      nut: "NUT-05 · NUT-08",
      endpoint: "POST /v1/melt/bolt11",
      detail: "LND PREIMAGE 9c4e… · 18 SAT FEE RESERVE RETURNED",
      dotColor: "var(--mint)",
      anchorProgress: 0.93,
    }),
  ]);

  const VAULT_META = Object.freeze([
    Object.freeze({
      code: "STRATUM 01 // SERIALIZABLE SSI",
      badge: "POSTGRESQL 18",
      short: "SERIALIZABLE SSI",
      sub: "5s stmt · 10x retry · 0–4 tx",
    }),
    Object.freeze({
      code: "STRATUM 02 // SQL DOMAINS",
      badge: "SCHEMA LAYER",
      short: "SECP256K1 DOMAINS",
      sub: "cashu_point · cashu_scalar · PK",
    }),
    Object.freeze({
      code: "STRATUM 03 // CRATE FIREWALL",
      badge: "LINT-ENFORCED",
      short: "ZERO NETWORK CRATES",
      sub: "cashu · db · features · handlers",
    }),
    Object.freeze({
      code: "STRATUM 04 // CUSTODY & OCI",
      badge: "ROOTLESS UID 65532",
      short: "RAM ENCLAVE & OCI",
      sub: "MINT_SEED · forbid(unsafe) · 65532",
    }),
  ]);

  function assert(condition, message) {
    if (!condition) {
      throw new Error(`serialmint site invariant violated: ${message}`);
    }
  }

  function assertConfig() {
    const themeValues = Object.values(THEMES);
    assert(themeValues.length === 2, "expected exactly two themes");
    for (let i = 0; i < themeValues.length; i += 1) {
      const meta = THEME_META[themeValues[i]];
      assert(meta !== undefined, "missing theme metadata");
      assert(typeof meta.color === "string" && meta.color.length > 0, "invalid theme color");
      assert(
        typeof meta.buttonLabel === "string" && meta.buttonLabel.length > 0,
        "invalid theme button label",
      );
    }
    assert(CHAPTER_META.length === CHAPTER_COUNT, "chapter metadata count mismatch");
    assert(VAULT_META.length === VAULT_COUNT, "vault metadata count mismatch");
    assert(Object.values(NUT_FILTERS).length === 3, "expected three NUT filter values");
  }

  function clamp(value, min, max) {
    assert(Number.isFinite(value), "clamp value must be finite");
    assert(Number.isFinite(min) && Number.isFinite(max), "clamp bounds must be finite");
    assert(min <= max, "clamp min must not exceed max");
    if (value < min) {
      return min;
    }
    if (value > max) {
      return max;
    }
    return value;
  }

  function lerp(start, end, amount) {
    assert(
      Number.isFinite(start) && Number.isFinite(end) && Number.isFinite(amount),
      "lerp arguments must be finite",
    );
    return start + (end - start) * amount;
  }

  function rangeProgress(value, start, end) {
    assert(end > start, "range end must exceed range start");
    return clamp((value - start) / (end - start), 0, 1);
  }

  function easeOutCubic(t) {
    const inv = 1 - clamp(t, 0, 1);
    return 1 - inv * inv * inv;
  }

  function easeInOutCubic(t) {
    const c = clamp(t, 0, 1);
    if (c < 0.5) {
      return 4 * c * c * c;
    }
    const f = -2 * c + 2;
    return 1 - (f * f * f) / 2;
  }

  const PALETTE_FALLBACKS = Object.freeze({
    [THEMES.LIGHT]: Object.freeze({
      bg: "#f6f1e7",
      elev: "#ede6d7",
      plate: "#fcf9f2",
      code: "#e7dfd0",
      ink: "#151310",
      ink2: "#474239",
      ink3: "#5e574c",
      line: "rgba(21, 19, 16, 0.14)",
      lineStrong: "rgba(21, 19, 16, 0.28)",
      brass: "#8b570c",
      brassBright: "#6f4307",
      brassGlow: "rgba(139, 87, 12, 0.15)",
      brassSoft: "rgba(139, 87, 12, 0.11)",
      mint: "#0a5a43",
      mintGlow: "rgba(13, 108, 81, 0.18)",
      mintSoft: "rgba(10, 90, 67, 0.11)",
      vermilion: "#9c2419",
      vermilionSoft: "rgba(156, 36, 25, 0.11)",
    }),
    [THEMES.DARK]: Object.freeze({
      bg: "#070706",
      elev: "#0e0d0b",
      plate: "#151411",
      code: "#0a0a08",
      ink: "#f4eee3",
      ink2: "#b6ad9f",
      ink3: "#9a9183",
      line: "rgba(244, 238, 227, 0.11)",
      lineStrong: "rgba(244, 238, 227, 0.24)",
      brass: "#e2b25c",
      brassBright: "#f3cc82",
      brassGlow: "rgba(226, 178, 92, 0.18)",
      brassSoft: "rgba(226, 178, 92, 0.13)",
      mint: "#5fd4ae",
      mintGlow: "rgba(95, 212, 174, 0.22)",
      mintSoft: "rgba(95, 212, 174, 0.13)",
      vermilion: "#f07167",
      vermilionSoft: "rgba(240, 113, 103, 0.14)",
    }),
  });

  let cachedPaletteTheme = null;
  let cachedPalette = null;

  function invalidatePaletteCache() {
    cachedPaletteTheme = null;
    cachedPalette = null;
  }

  function readCssToken(style, name, fallback) {
    if (style !== null) {
      const value = style.getPropertyValue(name).trim();
      if (value.length > 0) {
        return value;
      }
    }
    return fallback;
  }

  function getPalette() {
    const root = document.documentElement;
    const theme = resolveTheme(root);
    if (cachedPalette !== null && cachedPaletteTheme === theme) {
      return cachedPalette;
    }
    const light = theme === THEMES.LIGHT;
    const fallback = PALETTE_FALLBACKS[theme];
    const style = typeof window.getComputedStyle === "function"
      ? window.getComputedStyle(root)
      : null;
    const palette = Object.freeze({
      light,
      bg: readCssToken(style, "--bg", fallback.bg),
      elev: readCssToken(style, "--bg-elev", fallback.elev),
      plate: readCssToken(style, "--bg-plate", fallback.plate),
      code: readCssToken(style, "--bg-code", fallback.code),
      ink: readCssToken(style, "--ink", fallback.ink),
      ink2: readCssToken(style, "--ink-2", fallback.ink2),
      ink3: readCssToken(style, "--ink-3", fallback.ink3),
      line: readCssToken(style, "--canvas-line", fallback.line),
      lineStrong: readCssToken(style, "--canvas-line-strong", fallback.lineStrong),
      brass: readCssToken(style, "--brass", fallback.brass),
      brassBright: readCssToken(style, "--brass-bright", fallback.brassBright),
      brassGlow: readCssToken(style, "--canvas-brass-glow", fallback.brassGlow),
      brassSoft: readCssToken(style, "--brass-soft", fallback.brassSoft),
      mint: readCssToken(style, "--mint", fallback.mint),
      mintGlow: readCssToken(style, "--canvas-mint-glow", fallback.mintGlow),
      mintSoft: readCssToken(style, "--mint-soft", fallback.mintSoft),
      vermilion: readCssToken(style, "--vermilion", fallback.vermilion),
      vermilionSoft: readCssToken(style, "--vermilion-soft", fallback.vermilionSoft),
    });
    cachedPaletteTheme = theme;
    cachedPalette = palette;
    return palette;
  }

  function roundRectPath(ctx, x, y, w, h, r) {
    const rad = Math.min(r, w / 2, h / 2);
    ctx.beginPath();
    ctx.moveTo(x + rad, y);
    ctx.arcTo(x + w, y, x + w, y + h, rad);
    ctx.arcTo(x + w, y + h, x, y + h, rad);
    ctx.arcTo(x, y + h, x, y, rad);
    ctx.arcTo(x, y, x + w, y, rad);
    ctx.closePath();
  }

  function cubicPoint(p0, p1, p2, p3, t) {
    const u = 1 - t;
    const tt = t * t;
    const uu = u * u;
    const uuu = uu * u;
    const ttt = tt * t;
    return {
      x: uuu * p0.x + 3 * uu * t * p1.x + 3 * u * tt * p2.x + ttt * p3.x,
      y: uuu * p0.y + 3 * uu * t * p1.y + 3 * u * tt * p2.y + ttt * p3.y,
    };
  }

  function drawPartialBezier(ctx, p0, p1, p2, p3, progress) {
    const clamped = clamp(progress, 0, 1);
    if (clamped <= 0.001) {
      return;
    }
    const steps = 40;
    const maxStep = Math.max(1, Math.floor(steps * clamped));
    ctx.beginPath();
    ctx.moveTo(p0.x, p0.y);
    for (let i = 1; i <= maxStep; i += 1) {
      const t = (i / maxStep) * clamped;
      const pt = cubicPoint(p0, p1, p2, p3, t);
      ctx.lineTo(pt.x, pt.y);
    }
    ctx.stroke();
  }

  function drawGuilloche(ctx, radius, petals, amplitude, phase, strokeStyle, lineWidth) {
    const steps = 220;
    ctx.beginPath();
    for (let i = 0; i <= steps; i += 1) {
      const a = (i / steps) * Math.PI * 2;
      const r = radius + Math.sin(a * petals + phase) * amplitude;
      const x = Math.cos(a) * r;
      const y = Math.sin(a) * r;
      if (i === 0) {
        ctx.moveTo(x, y);
      } else {
        ctx.lineTo(x, y);
      }
    }
    ctx.closePath();
    ctx.strokeStyle = strokeStyle;
    ctx.lineWidth = lineWidth;
    ctx.stroke();
  }

  function drawIrisBlades(ctx, radius, closure, pal) {
    if (closure <= 0.01) {
      return;
    }
    const blades = 12;
    ctx.save();
    ctx.beginPath();
    ctx.arc(0, 0, radius, 0, Math.PI * 2);
    ctx.clip();

    const innerHole = lerp(radius * 0.98, 0, easeInOutCubic(closure));
    for (let i = 0; i < blades; i += 1) {
      const baseAngle = (i / blades) * Math.PI * 2 + closure * 0.72;
      ctx.save();
      ctx.rotate(baseAngle);
      ctx.beginPath();
      ctx.moveTo(innerHole, 0);
      ctx.lineTo(radius * 1.15, -radius * 0.42);
      ctx.lineTo(radius * 1.15, radius * 0.48);
      ctx.closePath();
      ctx.fillStyle = i % 2 === 0 ? pal.code : pal.plate;
      ctx.fill();
      ctx.strokeStyle = pal.brass;
      ctx.globalAlpha = 0.48 * closure;
      ctx.lineWidth = 1.1;
      ctx.stroke();
      ctx.restore();
    }

    ctx.beginPath();
    ctx.arc(0, 0, radius - 1, 0, Math.PI * 2);
    ctx.strokeStyle = pal.brassBright;
    ctx.lineWidth = 1.8;
    ctx.stroke();
    ctx.restore();
  }

  function isTheme(value) {
    return value === THEMES.DARK || value === THEMES.LIGHT;
  }

  function parseTheme(value) {
    if (isTheme(value)) {
      return value;
    }
    return null;
  }

  function oppositeTheme(theme) {
    assert(isTheme(theme), `expected valid theme, got ${String(theme)}`);
    const next = theme === THEMES.DARK ? THEMES.LIGHT : THEMES.DARK;
    assert(isTheme(next) && next !== theme, "opposite theme must be distinct and valid");
    return next;
  }

  function readStoredTheme() {
    try {
      return parseTheme(window.localStorage.getItem(THEME_STORAGE_KEY));
    } catch {
      return null;
    }
  }

  function writeStoredTheme(theme) {
    assert(isTheme(theme), `cannot store invalid theme ${String(theme)}`);
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, theme);
      return true;
    } catch {
      return false;
    }
  }

  function resolveTheme(root) {
    assert(root instanceof HTMLElement, "document root must be an element");
    const explicit = parseTheme(root.getAttribute("data-theme"));
    return explicit !== null ? explicit : THEMES.DARK;
  }

  function syncThemeMeta(theme) {
    assert(isTheme(theme), `cannot sync theme color for invalid theme ${String(theme)}`);
    const metas = document.querySelectorAll('meta[name="theme-color"]');
    assert(
      metas.length <= THEME_COLOR_METAS_MAX,
      `theme-color meta count ${metas.length} exceeds ${THEME_COLOR_METAS_MAX}`,
    );
    const color = THEME_META[theme].color;
    for (let i = 0; i < metas.length; i += 1) {
      if (metas[i] instanceof HTMLMetaElement) {
        metas[i].setAttribute("content", color);
      }
    }
  }

  function applyInitialTheme(root) {
    assert(root instanceof HTMLElement, "document root must be an element");
    const stored = readStoredTheme();
    if (stored !== null) {
      root.setAttribute("data-theme", stored);
    }
    syncThemeMeta(resolveTheme(root));
  }

  function initTheme(root, onThemeChange) {
    assert(root instanceof HTMLElement, "document root must be an element");
    const toggle = document.getElementById("theme-toggle");
    function refresh() {
      const current = resolveTheme(root);
      invalidatePaletteCache();
      getPalette();
      syncThemeMeta(current);
      if (toggle instanceof HTMLButtonElement) {
        toggle.hidden = false;
        const label = THEME_META[current].buttonLabel;
        toggle.textContent = label;
        const target = oppositeTheme(current);
        toggle.setAttribute("aria-label", `${label} — switch to ${target} theme`);
      }
      if (typeof onThemeChange === "function") {
        onThemeChange(current);
      }
    }

    refresh();

    if (toggle instanceof HTMLButtonElement) {
      toggle.addEventListener("click", () => {
        const next = oppositeTheme(resolveTheme(root));
        root.setAttribute("data-theme", next);
        writeStoredTheme(next);
        refresh();
      });
    }
  }

  function initMobileMenu() {
    const header = document.getElementById("site-header");
    const toggle = document.getElementById("menu-toggle");
    const drawer = document.getElementById("mobile-drawer");
    if (
      !(header instanceof HTMLElement) ||
      !(toggle instanceof HTMLButtonElement) ||
      !(drawer instanceof HTMLElement)
    ) {
      return;
    }

    let openScrollY = 0;

    function setOpen(open) {
      assert(typeof open === "boolean", "mobile drawer state must be boolean");
      const restoreFocus =
        !open &&
        document.activeElement instanceof Node &&
        drawer.contains(document.activeElement);
      if (open) {
        openScrollY = window.scrollY;
      }
      drawer.hidden = !open;
      toggle.setAttribute("aria-expanded", open ? "true" : "false");
      toggle.setAttribute("aria-label", open ? "Close navigation menu" : "Open navigation menu");
      toggle.textContent = open ? "Close" : "Menu";
      if (restoreFocus) {
        toggle.focus({ preventScroll: true });
      }
    }

    toggle.addEventListener("click", () => {
      setOpen(drawer.hidden);
    });

    const links = drawer.querySelectorAll("a");
    assert(links.length <= NAV_LINKS_MAX, "mobile drawer link count exceeded cap");
    for (let i = 0; i < links.length; i += 1) {
      links[i].addEventListener("click", () => {
        setOpen(false);
      });
    }

    function closeFromOutside(event) {
      if (drawer.hidden) {
        return;
      }
      if (event.target instanceof Node && header.contains(event.target)) {
        return;
      }
      setOpen(false);
    }

    document.addEventListener("pointerdown", closeFromOutside);
    document.addEventListener("focusin", closeFromOutside);

    window.addEventListener(
      "scroll",
      () => {
        if (drawer.hidden) {
          return;
        }
        if (Math.abs(window.scrollY - openScrollY) >= MOBILE_DRAWER_SCROLL_CLOSE_PX) {
          setOpen(false);
        }
      },
      { passive: true },
    );

    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && !drawer.hidden) {
        setOpen(false);
        toggle.focus();
      }
    });

    if (typeof window.matchMedia === "function") {
      const desktopQuery = window.matchMedia("(min-width: 769px)");
      if (typeof desktopQuery.addEventListener === "function") {
        desktopQuery.addEventListener("change", (event) => {
          if (event.matches && !drawer.hidden) {
            setOpen(false);
          }
        });
      }
    }
  }

  function initHeroMedallion(reducedMotionQuery) {
    const canvas = document.getElementById("hero-canvas");
    const readout = document.getElementById("hero-iris-readout");
    const motionToggle = document.getElementById("hero-motion-toggle");
    if (!(canvas instanceof HTMLCanvasElement)) {
      return { redraw: () => {}, setScrollRatio: () => {} };
    }
    const ctx = canvas.getContext("2d");
    if (ctx === null) {
      return { redraw: () => {}, setScrollRatio: () => {} };
    }

    let size = 480;
    let time = 0.8;
    let scrollRatio = 0;
    let latestScrollRatio = 0;
    let pointerX = 0;
    let pointerY = 0;
    let rafId = 0;
    let visible = true;
    let userPaused = false;
    let reducedMotion = reducedMotionQuery.matches;

    function resize() {
      const rect = canvas.getBoundingClientRect();
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const nextSize = Math.max(240, Math.round(rect.width || 440));
      const nextPx = Math.round(nextSize * dpr);
      size = nextSize;
      if (canvas.width !== nextPx || canvas.height !== nextPx) {
        canvas.width = nextPx;
        canvas.height = nextPx;
      }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    }

    function drawFrame() {
      const pal = getPalette();
      const cx = size * 0.5;
      const cy = size * 0.5;
      const r = size * 0.39;

      ctx.clearRect(0, 0, size, size);

      const glow = ctx.createRadialGradient(
        cx + pointerX * 22,
        cy + pointerY * 22,
        r * 0.08,
        cx,
        cy,
        r * 1.24,
      );
      glow.addColorStop(0, pal.brassGlow);
      glow.addColorStop(0.6, "rgba(0,0,0,0)");
      ctx.fillStyle = glow;
      ctx.fillRect(0, 0, size, size);

      ctx.save();
      ctx.translate(cx, cy);

      ctx.beginPath();
      ctx.arc(0, 0, r * 1.12, 0, Math.PI * 2);
      ctx.strokeStyle = pal.line;
      ctx.lineWidth = 1;
      ctx.stroke();

      const ticks = 32;
      for (let i = 0; i < ticks; i += 1) {
        const angle = (i / ticks) * Math.PI * 2 + time * 0.06 + scrollRatio * 0.45;
        const major = i % 4 === 0;
        const inner = major ? r * 0.96 : r * 1.01;
        const outer = major ? r * 1.10 : r * 1.06;
        ctx.beginPath();
        ctx.moveTo(Math.cos(angle) * inner, Math.sin(angle) * inner);
        ctx.lineTo(Math.cos(angle) * outer, Math.sin(angle) * outer);
        ctx.strokeStyle = major ? pal.brass : pal.lineStrong;
        ctx.lineWidth = major ? 1.5 : 0.9;
        ctx.stroke();
      }

      const rimGrad = ctx.createLinearGradient(-r, -r, r, r);
      rimGrad.addColorStop(0, pal.brassBright);
      rimGrad.addColorStop(0.5, pal.brass);
      rimGrad.addColorStop(1, pal.lineStrong);

      ctx.beginPath();
      ctx.arc(0, 0, r * 0.92, 0, Math.PI * 2);
      ctx.fillStyle = pal.plate;
      ctx.fill();
      ctx.strokeStyle = rimGrad;
      ctx.lineWidth = 2;
      ctx.stroke();

      ctx.save();
      ctx.rotate(time * 0.05);
      drawGuilloche(ctx, r * 0.78, 16, r * 0.055, 0, pal.brassSoft, 1.15);
      drawGuilloche(ctx, r * 0.78, 16, r * 0.055, Math.PI, pal.line, 0.95);
      drawGuilloche(ctx, r * 0.62, 12, r * 0.036, time * 0.2, pal.mintSoft, 1);
      ctx.restore();

      ctx.beginPath();
      ctx.arc(0, 0, r * 0.56, 0, Math.PI * 2);
      ctx.fillStyle = pal.bg;
      ctx.fill();
      ctx.strokeStyle = pal.lineStrong;
      ctx.lineWidth = 1.2;
      ctx.stroke();

      const irisClosure = clamp(
        reducedMotion
          ? 0.22
          : 0.14 + Math.sin(time * 0.55) * 0.06 + scrollRatio * 0.84,
        0,
        0.98,
      );

      const faceAlpha = clamp(1 - irisClosure * 1.5, 0, 1);
      if (faceAlpha > 0.02) {
        ctx.save();
        ctx.globalAlpha = faceAlpha;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";

        ctx.fillStyle = pal.brassBright;
        ctx.font = `400 ${Math.round(r * 0.34)}px "Instrument Serif", Georgia, serif`;
        ctx.fillText("1,024", 0, -r * 0.08);

        ctx.fillStyle = pal.ink2;
        ctx.font = `600 ${Math.round(r * 0.085)}px "Geist Mono", monospace`;
        ctx.fillText("SAT · Y = H(x)", 0, r * 0.15);

        ctx.fillStyle = pal.mint;
        ctx.font = `600 ${Math.round(r * 0.072)}px "Geist Mono", monospace`;
        ctx.fillText("DLEQ · NUT-12", 0, r * 0.30);
        ctx.restore();
      }

      drawIrisBlades(ctx, r * 0.56, irisClosure, pal);

      const sealedAlpha = clamp((irisClosure - 0.58) / 0.32, 0, 1);
      if (sealedAlpha > 0.02) {
        ctx.save();
        ctx.globalAlpha = sealedAlpha;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = pal.brassBright;
        ctx.font = `600 ${Math.round(r * 0.12)}px "Geist Mono", monospace`;
        ctx.fillText("B_ = Y + r·G", 0, -r * 0.05);
        ctx.fillStyle = pal.mint;
        ctx.font = `600 ${Math.round(r * 0.075)}px "Geist Mono", monospace`;
        ctx.fillText("BLINDED · 0 BITS LEAKED", 0, r * 0.13);
        ctx.restore();
      }

      ctx.save();
      ctx.rotate(-time * 0.14);
      ctx.setLineDash([10, 8]);
      ctx.beginPath();
      ctx.arc(0, 0, r * 0.99, 0, Math.PI * 1.2);
      ctx.strokeStyle = pal.brass;
      ctx.lineWidth = 1.25;
      ctx.stroke();

      ctx.setLineDash([4, 7]);
      ctx.beginPath();
      ctx.arc(0, 0, r * 0.99, Math.PI * 1.32, Math.PI * 1.9);
      ctx.strokeStyle = pal.mint;
      ctx.stroke();
      ctx.restore();

      ctx.restore();

      if (readout) {
        readout.textContent = irisClosure > 0.52
          ? "IRIS: SEALED · B_ = Y + r·G"
          : "IRIS: OPEN · Y = H(x)";
      }
    }

    function syncMotionToggle() {
      if (!(motionToggle instanceof HTMLButtonElement)) {
        return;
      }
      motionToggle.hidden = reducedMotion;
      motionToggle.classList.toggle("is-paused", userPaused);
      motionToggle.textContent = userPaused ? "Play" : "Pause";
      motionToggle.setAttribute(
        "aria-label",
        userPaused ? "Play hero medallion animation" : "Pause hero medallion animation",
      );
    }

    function tick() {
      rafId = 0;
      if (!visible || userPaused || reducedMotion) {
        return;
      }
      time += 0.012;
      drawFrame();
      rafId = window.requestAnimationFrame(tick);
    }

    function start() {
      if (reducedMotion || userPaused) {
        drawFrame();
        return;
      }
      if (visible && rafId === 0) {
        rafId = window.requestAnimationFrame(tick);
      }
    }

    function stop() {
      if (rafId !== 0) {
        window.cancelAnimationFrame(rafId);
        rafId = 0;
      }
    }

    if (motionToggle instanceof HTMLButtonElement) {
      motionToggle.addEventListener("click", () => {
        userPaused = !userPaused;
        syncMotionToggle();
        if (userPaused) {
          stop();
        } else {
          scrollRatio = latestScrollRatio;
          start();
        }
      });
    }

    syncMotionToggle();
    resize();
    drawFrame();

    if (typeof IntersectionObserver === "function") {
      const obs = new IntersectionObserver((entries) => {
        visible = entries[0] ? entries[0].isIntersecting : true;
        if (visible) {
          start();
        } else {
          stop();
        }
      });
      obs.observe(canvas);
    } else {
      start();
    }

    const heroEl = document.getElementById("hero");
    if (heroEl instanceof HTMLElement) {
      heroEl.addEventListener("pointermove", (ev) => {
        if (reducedMotion || userPaused) {
          return;
        }
        const rect = heroEl.getBoundingClientRect();
        pointerX = clamp(((ev.clientX - rect.left) / Math.max(1, rect.width) - 0.5) * 2, -1, 1);
        pointerY = clamp(((ev.clientY - rect.top) / Math.max(1, rect.height) - 0.5) * 2, -1, 1);
      }, { passive: true });
    }

    window.addEventListener("resize", () => {
      resize();
      drawFrame();
    }, { passive: true });

    if (typeof reducedMotionQuery.addEventListener === "function") {
      reducedMotionQuery.addEventListener("change", () => {
        reducedMotion = reducedMotionQuery.matches;
        syncMotionToggle();
        stop();
        start();
      });
    }

    return {
      redraw: drawFrame,
      setScrollRatio: (ratio) => {
        latestScrollRatio = clamp(ratio, 0, 1);
        if (!userPaused) {
          scrollRatio = latestScrollRatio;
        }
      },
    };
  }

  function createChamberRenderer(canvas) {
    const ctx = canvas.getContext("2d");
    const W = 960;
    const H = 600;
    let dpr = 1;

    function syncSize() {
      dpr = Math.min(window.devicePixelRatio || 1, 2);
      const nextW = Math.round(W * dpr);
      const nextH = Math.round(H * dpr);
      if (canvas.width !== nextW || canvas.height !== nextH) {
        canvas.width = nextW;
        canvas.height = nextH;
      }
    }
    syncSize();

    function drawBox(x, y, w, h, title, value, accent, pal) {
      ctx.save();
      roundRectPath(ctx, x, y, w, h, 10);
      ctx.fillStyle = pal.plate;
      ctx.fill();
      ctx.strokeStyle = accent || pal.lineStrong;
      ctx.lineWidth = 1.4;
      ctx.stroke();

      ctx.fillStyle = pal.ink3;
      ctx.font = '600 12px "Geist Mono", monospace';
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      ctx.fillText(title, x + 16, y + 23);

      ctx.fillStyle = accent || pal.ink;
      ctx.font = '600 15px "Geist Mono", monospace';
      ctx.fillText(value, x + 16, y + 48);
      ctx.restore();
    }

    function drawCoin(x, y, scale, alpha, opts, pal) {
      if (alpha <= 0.01) {
        return;
      }
      ctx.save();
      ctx.globalAlpha = alpha;
      ctx.translate(x, y);
      ctx.scale(scale, scale);

      if (opts.dleqGlow > 0.01) {
        const g = ctx.createRadialGradient(0, 0, 28, 0, 0, 112);
        g.addColorStop(0, pal.mintGlow);
        g.addColorStop(1, "rgba(0,0,0,0)");
        ctx.fillStyle = g;
        ctx.beginPath();
        ctx.arc(0, 0, 112, 0, Math.PI * 2);
        ctx.fill();
      }

      const r = 74;
      ctx.beginPath();
      ctx.arc(0, 0, r, 0, Math.PI * 2);
      ctx.fillStyle = pal.elev;
      ctx.fill();
      ctx.strokeStyle = opts.mintRim ? pal.mint : pal.brass;
      ctx.lineWidth = 2.4;
      ctx.stroke();

      drawGuilloche(ctx, r * 0.84, 16, 4, opts.spin || 0, pal.brassSoft, 1.1);

      ctx.beginPath();
      ctx.arc(0, 0, r * 0.72, 0, Math.PI * 2);
      ctx.fillStyle = pal.bg;
      ctx.fill();
      ctx.strokeStyle = pal.lineStrong;
      ctx.lineWidth = 1;
      ctx.stroke();

      const innerAlpha = clamp(1 - opts.shroud * 2.2, 0, 1);
      if (innerAlpha > 0.02) {
        ctx.save();
        ctx.globalAlpha = alpha * innerAlpha;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = pal.brassBright;
        ctx.font = '400 24px "Instrument Serif", Georgia, serif';
        ctx.fillText("1,024 sat", 0, -16);
        ctx.fillStyle = pal.ink;
        ctx.font = '600 15px "Geist Mono", monospace';
        ctx.fillText(opts.eq, 0, 8);
        ctx.fillStyle = opts.mintRim ? pal.mint : pal.ink3;
        ctx.font = '600 10.5px "Geist Mono", monospace';
        ctx.fillText(opts.sub, 0, 27);
        ctx.restore();
      }

      drawIrisBlades(ctx, r * 0.78, opts.shroud, pal);

      const shroudLabelAlpha = clamp((opts.shroud - 0.65) / 0.3, 0, 1);
      if (shroudLabelAlpha > 0.02) {
        ctx.save();
        ctx.globalAlpha = alpha * shroudLabelAlpha;
        ctx.beginPath();
        ctx.arc(0, 0, r * 0.71, 0, Math.PI * 2);
        ctx.fillStyle = pal.bg;
        ctx.fill();
        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 1.2;
        ctx.stroke();

        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = pal.brassBright;
        ctx.font = '600 12px "Geist Mono", monospace';
        ctx.fillText(opts.shroudEq, 0, -7);
        ctx.fillStyle = opts.signed ? pal.mint : pal.ink2;
        ctx.font = '600 9px "Geist Mono", monospace';
        ctx.fillText(opts.shroudSub, 0, 12);
        ctx.restore();
      }

      if (opts.dleqGlow > 0.02) {
        ctx.save();
        ctx.globalAlpha = alpha * opts.dleqGlow;
        ctx.setLineDash([8, 6]);
        ctx.beginPath();
        ctx.arc(0, 0, r + 12, 0, Math.PI * 2);
        ctx.strokeStyle = pal.mint;
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.setLineDash([]);

        roundRectPath(ctx, -98, -r - 44, 196, 28, 14);
        ctx.fillStyle = pal.plate;
        ctx.fill();
        ctx.strokeStyle = pal.mint;
        ctx.lineWidth = 1.4;
        ctx.stroke();
        ctx.fillStyle = pal.mint;
        ctx.font = '600 11.5px "Geist Mono", monospace';
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText("DLEQ VERIFIED OFFLINE", 0, -r - 30);
        ctx.restore();
      }

      ctx.restore();
    }

    function render(p) {
      if (ctx === null) {
        return;
      }
      const pal = getPalette();
      const clamped = clamp(p, 0, 1);

      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, W, H);
      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, W, H);

      ctx.fillStyle = pal.line;
      for (let gx = 24; gx < W; gx += 32) {
        for (let gy = 24; gy < H; gy += 32) {
          ctx.fillRect(gx, gy, 1.5, 1.5);
        }
      }

      ctx.save();
      ctx.strokeStyle = pal.lineStrong;
      ctx.lineWidth = 1.4;
      ctx.setLineDash([5, 7]);
      ctx.beginPath();
      ctx.moveTo(W * 0.5, 32);
      ctx.lineTo(W * 0.5, H - 54);
      ctx.stroke();
      ctx.setLineDash([]);

      ctx.font = '600 12px "Geist Mono", monospace';
      ctx.fillStyle = pal.ink3;
      ctx.textAlign = "left";
      ctx.fillText("WALLET ENCLAVE (PRIVATE)", 32, 38);
      ctx.textAlign = "right";
      ctx.fillText("SERIALMINT · POSTGRESQL 18", W - 32, 38);

      const boundaryText = clamped >= 0.60 && clamped < 0.80
        ? "SERIALIZABLE BARRIER"
        : clamped >= 0.24 && clamped < 0.58
          ? "ONLY B_ & C_ CROSS"
          : "TRUST BOUNDARY";
      roundRectPath(ctx, W * 0.5 - 102, H - 46, 204, 28, 6);
      ctx.fillStyle = pal.plate;
      ctx.fill();
      ctx.strokeStyle = pal.lineStrong;
      ctx.lineWidth = 1.1;
      ctx.stroke();
      ctx.fillStyle = pal.ink2;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.font = '600 11px "Geist Mono", monospace';
      ctx.fillText(boundaryText, W * 0.5, H - 32);
      ctx.restore();

      const mintOp = 1 - easeInOutCubic(rangeProgress(clamped, 0.17, 0.22));
      if (mintOp > 0.01) {
        const flow = easeOutCubic(rangeProgress(clamped, 0.01, 0.14));
        ctx.save();
        ctx.globalAlpha = mintOp;

        const p0 = { x: 140, y: 170 };
        const p1 = { x: 300, y: 170 };
        const p2 = { x: 420, y: 170 };
        const p3 = { x: 540, y: 170 };
        ctx.strokeStyle = pal.lineStrong;
        ctx.lineWidth = 2.4;
        ctx.beginPath();
        ctx.moveTo(p0.x, p0.y);
        ctx.lineTo(p3.x, p3.y);
        ctx.stroke();

        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 3.2;
        drawPartialBezier(ctx, p0, p1, p2, p3, flow);

        const q0 = { x: 740, y: 170 };
        const q1 = { x: 785, y: 170 };
        const q2 = { x: 790, y: 215 };
        const q3 = { x: 790, y: 280 };
        ctx.strokeStyle = pal.lineStrong;
        ctx.lineWidth = 2.4;
        ctx.beginPath();
        ctx.moveTo(q0.x, q0.y);
        ctx.bezierCurveTo(q1.x, q1.y, q2.x, q2.y, q3.x, q3.y);
        ctx.stroke();

        const flow2 = easeOutCubic(rangeProgress(clamped, 0.08, 0.16));
        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 3.2;
        drawPartialBezier(ctx, q0, q1, q2, q3, flow2);

        if (flow > 0.05 && flow < 0.98) {
          const pkt = cubicPoint(p0, p1, p2, p3, flow);
          ctx.beginPath();
          ctx.arc(pkt.x, pkt.y, 7, 0, Math.PI * 2);
          ctx.fillStyle = pal.brassBright;
          ctx.fill();
        }

        ctx.beginPath();
        ctx.arc(110, 170, 34, 0, Math.PI * 2);
        ctx.fillStyle = pal.elev;
        ctx.fill();
        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.fillStyle = pal.brassBright;
        ctx.beginPath();
        ctx.moveTo(114, 152);
        ctx.lineTo(99, 172);
        ctx.lineTo(110, 172);
        ctx.lineTo(106, 189);
        ctx.lineTo(121, 168);
        ctx.lineTo(110, 168);
        ctx.closePath();
        ctx.fill();
        ctx.fillStyle = pal.ink3;
        ctx.font = '600 11px "Geist Mono", monospace';
        ctx.textAlign = "center";
        ctx.fillText("LND BOLT11", 110, 224);

        const isPaid = flow > 0.62;
        drawBox(
          540,
          134,
          204,
          72,
          "OUTBOX + LISTEN/NOTIFY",
          isPaid ? "QUOTE: PAID" : "QUOTE: UNPAID",
          isPaid ? pal.mint : pal.brass,
          pal,
        );

        ctx.beginPath();
        ctx.arc(790, 348, 66, 0, Math.PI * 2);
        ctx.fillStyle = pal.elev;
        ctx.fill();
        ctx.strokeStyle = pal.line;
        ctx.lineWidth = 3;
        ctx.stroke();

        ctx.beginPath();
        ctx.arc(790, 348, 66, -Math.PI * 0.5, -Math.PI * 0.5 + Math.PI * 2 * flow2);
        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 3.5;
        ctx.stroke();

        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = pal.ink;
        ctx.font = '600 22px "Geist Mono", monospace';
        ctx.fillText("1,024", 790, 340);
        ctx.fillStyle = pal.ink3;
        ctx.font = '600 11px "Geist Mono", monospace';
        ctx.fillText("SAT SETTLED", 790, 364);
        ctx.restore();
      }

      const blindIn = easeInOutCubic(rangeProgress(clamped, 0.20, 0.25));
      const blindOut = 1 - easeInOutCubic(rangeProgress(clamped, 0.36, 0.41));
      const blindOp = Math.min(blindIn, blindOut);
      if (blindOp > 0.01) {
        ctx.save();
        ctx.globalAlpha = blindOp;
        drawBox(
          56,
          444,
          360,
          72,
          "WALLET KEEPS PRIVATE BLINDING KEY",
          "r = 0x7c4e… (never leaves device)",
          pal.mint,
          pal,
        );
        drawBox(
          544,
          444,
          360,
          72,
          "MINT SEES ONLY BLINDED POINT B_",
          "02a9f4c8… (0 bits about secret x)",
          pal.brass,
          pal,
        );

        const trail = easeInOutCubic(rangeProgress(clamped, 0.29, 0.39));
        if (trail > 0.02) {
          ctx.setLineDash([6, 6]);
          ctx.strokeStyle = pal.brass;
          ctx.lineWidth = 1.8;
          ctx.beginPath();
          ctx.moveTo(240, 290);
          ctx.lineTo(lerp(240, 720, trail), 290);
          ctx.stroke();
          ctx.setLineDash([]);
        }
        ctx.restore();
      }

      const pressIn = easeInOutCubic(rangeProgress(clamped, 0.37, 0.43));
      const pressOut = 1 - easeInOutCubic(rangeProgress(clamped, 0.56, 0.62));
      const pressOp = Math.min(pressIn, pressOut);
      if (pressOp > 0.01) {
        const strike = Math.sin(rangeProgress(clamped, 0.42, 0.50) * Math.PI);
        ctx.save();
        ctx.globalAlpha = pressOp;

        roundRectPath(ctx, 540, 72, 360, 444, 14);
        ctx.fillStyle = pal.elev;
        ctx.fill();
        ctx.strokeStyle = pal.lineStrong;
        ctx.lineWidth = 1.5;
        ctx.stroke();

        ctx.fillStyle = pal.ink2;
        ctx.font = '600 12px "Geist Mono", monospace';
        ctx.textAlign = "left";
        ctx.fillText("ZEROIZE-ON-DROP RAM ENCLAVE", 564, 102);
        ctx.fillStyle = pal.ink3;
        ctx.font = '500 12px "Geist Mono", monospace';
        ctx.fillText("k = derive(MINT_SEED, 1024)", 564, 124);

        const topY = 148 + strike * 34;
        roundRectPath(ctx, 594, topY, 252, 46, 8);
        ctx.fillStyle = pal.plate;
        ctx.fill();
        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 1.8;
        ctx.stroke();
        ctx.fillStyle = pal.brassBright;
        ctx.font = '600 13px "Geist Mono", monospace';
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText("SIGNING DIE · k·B_", 720, topY + 23);

        const botY = 414 - strike * 34;
        roundRectPath(ctx, 594, botY, 252, 46, 8);
        ctx.fillStyle = pal.plate;
        ctx.fill();
        ctx.strokeStyle = pal.mint;
        ctx.lineWidth = 1.8;
        ctx.stroke();
        ctx.fillStyle = pal.mint;
        ctx.fillText("NUT-12 DLEQ(e, s)", 720, botY + 23);

        if (strike > 0.25) {
          ctx.beginPath();
          ctx.arc(720, 290, 74 + strike * 46, 0, Math.PI * 2);
          ctx.strokeStyle = pal.brassBright;
          ctx.globalAlpha = pressOp * (1 - strike) * 0.85;
          ctx.lineWidth = 2.4;
          ctx.stroke();
        }
        ctx.restore();
      }

      const pgIn = easeInOutCubic(rangeProgress(clamped, 0.59, 0.64));
      const pgOut = 1 - easeInOutCubic(rangeProgress(clamped, 0.77, 0.82));
      const pgOp = Math.min(pgIn, pgOut);
      if (pgOp > 0.01) {
        const race = easeOutCubic(rangeProgress(clamped, 0.62, 0.74));
        const atkFwd = easeOutCubic(rangeProgress(clamped, 0.62, 0.70));
        const atkBnc = easeOutCubic(rangeProgress(clamped, 0.70, 0.77));
        const shock = Math.sin(rangeProgress(clamped, 0.69, 0.75) * Math.PI);

        ctx.save();
        ctx.globalAlpha = pgOp;

        roundRectPath(ctx, 520, 86, 396, 424, 14);
        ctx.fillStyle = pal.elev;
        ctx.fill();
        ctx.strokeStyle = pal.lineStrong;
        ctx.lineWidth = 1.5;
        ctx.stroke();

        ctx.fillStyle = pal.ink;
        ctx.font = '600 13px "Geist Mono", monospace';
        ctx.textAlign = "left";
        ctx.fillText("BEGIN ISOLATION LEVEL SERIALIZABLE", 544, 118);
        ctx.fillStyle = pal.ink3;
        ctx.font = '500 12px "Geist Mono", monospace';
        ctx.fillText("NOT DEFERRABLE · stmt_timeout = 5s", 544, 140);

        ctx.strokeStyle = pal.mint;
        ctx.lineWidth = 4;
        ctx.beginPath();
        ctx.moveTo(548, 166);
        ctx.lineTo(548, 480);
        ctx.stroke();

        const tx1Alpha = lerp(0.32, 1, rangeProgress(clamped, 0.66, 0.72));
        ctx.save();
        ctx.globalAlpha = pgOp * tx1Alpha;
        roundRectPath(ctx, 574, 174, 316, 84, 8);
        ctx.fillStyle = pal.mintSoft;
        ctx.fill();
        ctx.strokeStyle = pal.mint;
        ctx.lineWidth = 1.5;
        ctx.stroke();
        ctx.fillStyle = pal.mint;
        ctx.font = '600 13px "Geist Mono", monospace';
        ctx.fillText("TX1 · BOB SWAP (COMMIT)", 592, 204);
        ctx.fillStyle = pal.ink;
        ctx.font = '500 13px "Geist Mono", monospace';
        ctx.fillText("INSERT proofs(Y) -> SPENT", 592, 234);
        ctx.restore();

        const tx2Alpha = lerp(0.32, 1, rangeProgress(clamped, 0.69, 0.74));
        ctx.save();
        ctx.globalAlpha = pgOp * tx2Alpha;
        roundRectPath(ctx, 574, 286, 316, 84, 8);
        ctx.fillStyle = pal.vermilionSoft;
        ctx.fill();
        ctx.strokeStyle = pal.vermilion;
        ctx.lineWidth = 1.5;
        ctx.stroke();
        ctx.fillStyle = pal.vermilion;
        ctx.font = '600 13px "Geist Mono", monospace';
        ctx.fillText("TX2 · DOUBLE-SPEND RACE", 592, 316);
        ctx.fillStyle = pal.vermilion;
        ctx.font = '500 13px "Geist Mono", monospace';
        ctx.fillText("SQLSTATE 40001 / PK ABORT", 592, 346);
        ctx.restore();

        drawBox(
          574,
          398,
          316,
          76,
          "PRIMARY KEY BARRIER",
          "proofs(hashed_secret) UNIQUE",
          null,
          pal,
        );

        const bobX = lerp(164, 444, race);
        roundRectPath(ctx, bobX - 88, 186, 176, 58, 29);
        ctx.fillStyle = pal.plate;
        ctx.fill();
        ctx.strokeStyle = pal.mint;
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = pal.ink;
        ctx.font = '600 14px "Geist Mono", monospace';
        ctx.fillText("BOB (x, C)", bobX, 206);
        ctx.fillStyle = pal.mint;
        ctx.font = '600 11.5px "Geist Mono", monospace';
        ctx.fillText("SWAP -> FRESH C2", bobX, 226);

        const atkX = lerp(164, 448, atkFwd) - atkBnc * 110;
        roundRectPath(ctx, atkX - 88, 298, 176, 58, 29);
        ctx.fillStyle = pal.plate;
        ctx.fill();
        ctx.strokeStyle = pal.vermilion;
        ctx.lineWidth = 2;
        ctx.stroke();
        ctx.fillStyle = pal.vermilion;
        ctx.font = '600 14px "Geist Mono", monospace';
        ctx.fillText("CLONE (x, C)", atkX, 318);
        ctx.fillStyle = pal.ink2;
        ctx.font = '600 11.5px "Geist Mono", monospace';
        ctx.fillText("RACE ATTEMPT", atkX, 338);

        if (shock > 0.04) {
          ctx.beginPath();
          ctx.arc(548, 327, 16 + shock * 32, 0, Math.PI * 2);
          ctx.strokeStyle = pal.vermilion;
          ctx.globalAlpha = pgOp * shock * 0.9;
          ctx.lineWidth = 2.6;
          ctx.stroke();

          for (let s = 0; s < 8; s += 1) {
            const ang = Math.PI * 0.65 + (s / 7) * Math.PI * 0.7;
            const d1 = 18 + shock * 20;
            const d2 = 28 + shock * 46;
            ctx.beginPath();
            ctx.moveTo(548 + Math.cos(ang) * d1, 327 + Math.sin(ang) * d1);
            ctx.lineTo(548 + Math.cos(ang) * d2, 327 + Math.sin(ang) * d2);
            ctx.stroke();
          }
        }
        ctx.restore();
      }

      const meltOp = easeInOutCubic(rangeProgress(clamped, 0.79, 0.84));
      if (meltOp > 0.01) {
        const pay = easeOutCubic(rangeProgress(clamped, 0.82, 0.93));
        const chg = easeOutCubic(rangeProgress(clamped, 0.88, 0.97));
        ctx.save();
        ctx.globalAlpha = meltOp;

        const m0 = { x: 240, y: 290 };
        const m1 = { x: 470, y: 290 };
        const m2 = { x: 560, y: 205 };
        const m3 = { x: 700, y: 205 };
        ctx.strokeStyle = pal.lineStrong;
        ctx.lineWidth = 2.4;
        ctx.beginPath();
        ctx.moveTo(m0.x, m0.y);
        ctx.bezierCurveTo(m1.x, m1.y, m2.x, m2.y, m3.x, m3.y);
        ctx.stroke();

        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 3.2;
        drawPartialBezier(ctx, m0, m1, m2, m3, pay);

        const c0 = { x: 530, y: 290 };
        const c1 = { x: 485, y: 410 };
        const c2 = { x: 350, y: 432 };
        const c3 = { x: 240, y: 432 };
        ctx.strokeStyle = pal.lineStrong;
        ctx.lineWidth = 2.4;
        ctx.beginPath();
        ctx.moveTo(c0.x, c0.y);
        ctx.bezierCurveTo(c1.x, c1.y, c2.x, c2.y, c3.x, c3.y);
        ctx.stroke();

        ctx.strokeStyle = pal.mint;
        ctx.lineWidth = 3;
        drawPartialBezier(ctx, c0, c1, c2, c3, chg);

        roundRectPath(ctx, 700, 152, 206, 106, 12);
        ctx.fillStyle = pal.plate;
        ctx.fill();
        ctx.strokeStyle = pal.brass;
        ctx.lineWidth = 1.6;
        ctx.stroke();
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = pal.ink3;
        ctx.font = '600 12px "Geist Mono", monospace';
        ctx.fillText("BOLT11 SETTLED", 803, 180);
        ctx.fillStyle = pal.ink;
        ctx.font = '600 22px "Geist Mono", monospace';
        ctx.fillText("1,000 sat", 803, 208);
        ctx.fillStyle = pal.brassBright;
        ctx.font = '500 12px "Geist Mono", monospace';
        ctx.fillText("preimage 9c4e…", 803, 236);

        if (chg > 0.04) {
          ctx.save();
          ctx.globalAlpha = meltOp * chg;
          ctx.translate(240, 432);
          ctx.scale(lerp(0.7, 1, chg), lerp(0.7, 1, chg));
          ctx.beginPath();
          ctx.arc(0, 0, 44, 0, Math.PI * 2);
          ctx.fillStyle = pal.elev;
          ctx.fill();
          ctx.strokeStyle = pal.mint;
          ctx.lineWidth = 2.2;
          ctx.stroke();
          ctx.fillStyle = pal.mint;
          ctx.font = '600 16px "Geist Mono", monospace';
          ctx.fillText("18 sat", 0, -4);
          ctx.fillStyle = pal.ink3;
          ctx.font = '600 10px "Geist Mono", monospace';
          ctx.fillText("NUT-08 CHANGE", 0, 16);
          ctx.restore();
        }
        ctx.restore();
      }

      let coinX = 240;
      let coinY = 290;
      let coinScale = 1;
      let coinAlpha = 1;

      if (clamped < 0.20) {
        const rise = easeOutCubic(rangeProgress(clamped, 0.04, 0.16));
        coinX = 240;
        coinY = 338;
        coinScale = lerp(0.84, 1, rise);
        coinAlpha = lerp(0.35, 1, rise);
      } else if (clamped < 0.40) {
        const lift = easeInOutCubic(rangeProgress(clamped, 0.20, 0.27));
        const cross = easeInOutCubic(rangeProgress(clamped, 0.29, 0.39));
        coinX = lerp(240, 720, cross);
        coinY = lerp(338, 290, lift);
      } else if (clamped < 0.60) {
        const back = easeInOutCubic(rangeProgress(clamped, 0.50, 0.56));
        coinX = lerp(720, 240, back);
        coinY = 290;
      } else if (clamped < 0.80) {
        const out = 1 - easeInOutCubic(rangeProgress(clamped, 0.60, 0.63));
        const backIn = easeInOutCubic(rangeProgress(clamped, 0.77, 0.80));
        coinAlpha = Math.max(out, backIn);
        coinX = 240;
        coinY = 290;
      } else {
        const toMelt = easeInOutCubic(rangeProgress(clamped, 0.82, 0.92));
        coinX = lerp(240, 520, toMelt);
        coinY = 290;
        coinScale = lerp(1, 0.88, toMelt);
      }

      const shroudIn = easeInOutCubic(rangeProgress(clamped, 0.21, 0.27));
      const shroudOut = 1 - easeInOutCubic(rangeProgress(clamped, 0.525, 0.56));
      const shroud = clamped < 0.57 ? Math.min(shroudIn, shroudOut) : 0;

      const dleqIn = easeOutCubic(rangeProgress(clamped, 0.555, 0.58));
      const dleqOut = 1 - easeInOutCubic(rangeProgress(clamped, 0.60, 0.63));
      const dleqGlow = clamped >= 0.555 && clamped < 0.64 ? Math.min(dleqIn, dleqOut) : 0;

      const isSigned = clamped >= 0.46;
      const isUnblinded = clamped >= 0.55;
      const isSpent = clamped >= 0.87;

      drawCoin(
        coinX,
        coinY,
        coinScale,
        coinAlpha,
        {
          shroud,
          signed: isSigned,
          shroudEq: isSigned ? "C_ = k·B_" : "B_ = Y + r·G",
          shroudSub: isSigned ? "SIGNED · DLEQ" : "BLINDED · 02a9f4",
          eq: isSpent ? "SPENT" : isUnblinded ? "C = k·Y" : "Y = H(x)",
          sub: isSpent ? "BOLT11 MELT" : isUnblinded ? "UNLINKABLE" : "WALLET SECRET",
          mintRim: isUnblinded && !isSpent,
          dleqGlow,
          spin: clamped * Math.PI * 2,
        },
        pal,
      );
    }

    return { render, syncSize };
  }

  function initScrollChoreography(reducedMotionQuery, compactLayoutQuery, heroMedallion) {
    const meterFill = document.getElementById("scroll-meter-fill");
    const hero = document.getElementById("hero");
    const heroStage = document.getElementById("hero-stage");
    const track = document.getElementById("lifecycle-track");
    const chamberCanvas = document.getElementById("chamber-canvas");

    const elPhaseCode = document.getElementById("chamber-phase-code");
    const elNut = document.getElementById("chamber-nut");
    const elProgress = document.getElementById("chamber-progress-num");
    const elProgressBar = document.getElementById("chamber-progress-bar");
    const elDot = document.getElementById("chamber-dot");
    const elWireEndpoint = document.getElementById("wire-endpoint");
    const elWireDetail = document.getElementById("wire-detail");

    const tabs = document.querySelectorAll(".chapter-tab");
    const cards = document.querySelectorAll(".chapter-card");

    assert(tabs.length === CHAPTER_COUNT, "expected five chapter tabs");
    assert(cards.length === CHAPTER_COUNT, "expected five chapter cards");

    const chamber = chamberCanvas instanceof HTMLCanvasElement
      ? createChamberRenderer(chamberCanvas)
      : { render: () => {}, syncSize: () => {} };

    let activeChapter = null;
    let currentProgress = 0;
    let targetProgress = 0;
    let manualChapter = 0;
    let lastRenderedProgress = null;
    let chamberVisible = true;
    let rafPending = false;

    function isTapDrivenLifecycle() {
      return reducedMotionQuery.matches || compactLayoutQuery.matches;
    }

    function syncCardAccessibility() {
      const interactive = reducedMotionQuery.matches;
      for (let i = 0; i < CHAPTER_COUNT; i += 1) {
        const card = cards[i];
        const active = i === activeChapter;
        if (interactive) {
          card.removeAttribute("aria-hidden");
          card.setAttribute("tabindex", "0");
          card.setAttribute("role", "button");
          card.setAttribute("aria-pressed", active ? "true" : "false");
        } else {
          if (active) {
            card.removeAttribute("aria-hidden");
          } else {
            card.setAttribute("aria-hidden", "true");
          }
          card.removeAttribute("tabindex");
          card.removeAttribute("role");
          card.removeAttribute("aria-pressed");
          if (document.activeElement === card && card instanceof HTMLElement) {
            card.blur();
          }
        }
      }
    }

    function setActiveChapter(index) {
      assert(Number.isInteger(index), "chapter index must be an integer");
      const clamped = clamp(index, 0, CHAPTER_COUNT - 1);
      if (clamped === activeChapter) {
        return;
      }
      activeChapter = clamped;
      const meta = CHAPTER_META[clamped];

      if (elPhaseCode) {
        elPhaseCode.textContent = meta.code;
      }
      if (elNut) {
        elNut.textContent = meta.nut;
      }
      if (elWireEndpoint) {
        elWireEndpoint.textContent = meta.endpoint;
      }
      if (elWireDetail) {
        elWireDetail.textContent = meta.detail;
      }
      if (elDot) {
        elDot.style.background = meta.dotColor;
        elDot.style.boxShadow = `0 0 10px ${meta.dotColor}`;
      }

      for (let i = 0; i < CHAPTER_COUNT; i += 1) {
        const active = i === clamped;
        tabs[i].classList.toggle("is-active", active);
        tabs[i].setAttribute("aria-pressed", active ? "true" : "false");
        cards[i].classList.toggle("is-active", active);
      }
      syncCardAccessibility();
    }

    function chapterIndexAt(progress) {
      assert(progress >= 0 && progress <= 1, "chapter progress must be within [0, 1]");
      return Math.min(CHAPTER_COUNT - 1, Math.floor(progress * CHAPTER_COUNT));
    }

    function renderChamber(p) {
      const clamped = clamp(p, 0, 1);
      if (lastRenderedProgress === clamped) {
        return;
      }
      lastRenderedProgress = clamped;
      setActiveChapter(chapterIndexAt(clamped));

      if (elProgress) {
        elProgress.textContent = `${String(Math.round(clamped * 100)).padStart(2, "0")}%`;
      }
      if (elProgressBar) {
        elProgressBar.style.transform = `scaleX(${clamped.toFixed(4)})`;
      }
      chamber.render(clamped);
    }

    function heroHasVisibleFocus() {
      return hero instanceof HTMLElement && hero.querySelector(":focus-visible") !== null;
    }

    function computeScrollTargets() {
      const innerHeight = window.innerHeight;
      const scrollY = window.scrollY;
      const scrollHeight = document.documentElement.scrollHeight;
      const hasHero = hero instanceof HTMLElement && heroStage instanceof HTMLElement;
      const heroRect = hasHero ? hero.getBoundingClientRect() : null;
      const trackRect =
        track instanceof HTMLElement && !isTapDrivenLifecycle()
          ? track.getBoundingClientRect()
          : null;

      const maxScroll = Math.max(1, scrollHeight - innerHeight);
      const docProgress = clamp(scrollY / maxScroll, 0, 1);

      if (trackRect) {
        const scrollable = Math.max(1, trackRect.height - innerHeight);
        targetProgress = clamp(-trackRect.top / scrollable, 0, 1);
      }

      if (meterFill) {
        meterFill.style.transform = `scaleX(${docProgress.toFixed(4)})`;
      }

      if (heroRect) {
        const heroFade = clamp(-heroRect.top / Math.max(1, heroRect.height * 0.8), 0, 1);
        heroMedallion.setScrollRatio(heroFade);
        if (reducedMotionQuery.matches || heroHasVisibleFocus()) {
          heroStage.style.transform = "";
          heroStage.style.opacity = "";
        } else {
          const scale = lerp(1, 0.95, heroFade);
          const ty = lerp(0, -28, heroFade);
          const tyStr = ty.toFixed(1);
          const scStr = scale.toFixed(4);
          heroStage.style.transform = `translate3d(0, ${tyStr}px, 0) scale(${scStr})`;
          heroStage.style.opacity = String(lerp(1, 0.35, heroFade));
        }
      }
    }

    function stepAnimation() {
      rafPending = false;
      computeScrollTargets();

      if (isTapDrivenLifecycle()) {
        const anchor = CHAPTER_META[manualChapter].anchorProgress;
        currentProgress = anchor;
        targetProgress = anchor;
        if (chamberVisible) {
          renderChamber(anchor);
        }
        return;
      }

      if (!chamberVisible) {
        currentProgress = targetProgress;
        setActiveChapter(chapterIndexAt(currentProgress));
        return;
      }

      const diff = targetProgress - currentProgress;
      if (Math.abs(diff) < 0.0008) {
        currentProgress = targetProgress;
        renderChamber(currentProgress);
        return;
      }

      currentProgress += diff * 0.25;
      renderChamber(currentProgress);
      rafPending = true;
      window.requestAnimationFrame(stepAnimation);
    }

    function scheduleUpdate() {
      if (!rafPending) {
        rafPending = true;
        window.requestAnimationFrame(stepAnimation);
      }
    }

    function jumpToChapter(index) {
      const clamped = clamp(index, 0, CHAPTER_COUNT - 1);
      if (isTapDrivenLifecycle()) {
        manualChapter = clamped;
        const anchor = CHAPTER_META[clamped].anchorProgress;
        currentProgress = anchor;
        targetProgress = anchor;
        renderChamber(anchor);
        return;
      }
      if (!(track instanceof HTMLElement)) {
        return;
      }
      const rect = track.getBoundingClientRect();
      const trackTop = rect.top + window.scrollY;
      const scrollable = Math.max(1, rect.height - window.innerHeight);
      const destination = trackTop + CHAPTER_META[clamped].anchorProgress * scrollable;
      window.scrollTo({ top: destination, behavior: "smooth" });
    }

    for (let i = 0; i < CHAPTER_COUNT; i += 1) {
      tabs[i].addEventListener("click", () => {
        jumpToChapter(i);
      });
      cards[i].addEventListener("click", () => {
        if (reducedMotionQuery.matches) {
          jumpToChapter(i);
        }
      });
      cards[i].addEventListener("keydown", (event) => {
        if (!reducedMotionQuery.matches) {
          return;
        }
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          jumpToChapter(i);
        }
      });
    }

    if (hero instanceof HTMLElement) {
      hero.addEventListener("focusin", () => {
        if (heroStage instanceof HTMLElement && heroHasVisibleFocus()) {
          heroStage.style.transform = "";
          heroStage.style.opacity = "";
        }
        scheduleUpdate();
      });
      hero.addEventListener("focusout", scheduleUpdate);
    }

    window.addEventListener("scroll", scheduleUpdate, { passive: true });
    window.addEventListener("resize", () => {
      chamber.syncSize();
      lastRenderedProgress = null;
      scheduleUpdate();
    }, { passive: true });

    function handleLifecycleModeChange() {
      if (isTapDrivenLifecycle() && activeChapter !== null) {
        manualChapter = activeChapter;
      }
      syncCardAccessibility();
      chamber.syncSize();
      lastRenderedProgress = null;
      scheduleUpdate();
    }

    if (typeof reducedMotionQuery.addEventListener === "function") {
      reducedMotionQuery.addEventListener("change", handleLifecycleModeChange);
    }
    if (typeof compactLayoutQuery.addEventListener === "function") {
      compactLayoutQuery.addEventListener("change", handleLifecycleModeChange);
    }

    const observeTarget = track || chamberCanvas;
    if (typeof IntersectionObserver === "function" && observeTarget) {
      const obs = new IntersectionObserver(
        (entries) => {
          const entry = entries[entries.length - 1];
          chamberVisible = entry ? entry.isIntersecting : true;
          if (chamberVisible) {
            scheduleUpdate();
          }
        },
        { rootMargin: "100px 0px" },
      );
      obs.observe(observeTarget);
    }

    computeScrollTargets();
    currentProgress = isTapDrivenLifecycle()
      ? CHAPTER_META[manualChapter].anchorProgress
      : targetProgress;
    renderChamber(currentProgress);

    return {
      redraw: () => {
        lastRenderedProgress = null;
        if (chamberVisible) {
          renderChamber(
            isTapDrivenLifecycle()
              ? CHAPTER_META[manualChapter].anchorProgress
              : currentProgress,
          );
        }
      },
    };
  }

  function initBlindfoldLab() {
    const secretInput = document.getElementById("lab-secret");
    const secretHint = document.getElementById("lab-secret-hint");
    const rSlider = document.getElementById("lab-r");
    const rValEl = document.getElementById("lab-r-val");
    const btnRandSecret = document.getElementById("lab-random-secret");
    const btnRandR = document.getElementById("lab-random-r");
    const btnAudit = document.getElementById("lab-audit-btn");
    const auditLog = document.getElementById("lab-audit-log");
    const auditStatus = document.getElementById("lab-audit-status");
    const auditRows = document.getElementById("lab-audit-rows");
    const btnAuditDismiss = document.getElementById("lab-audit-dismiss");
    const labCanvas = document.getElementById("lab-canvas");
    const avalancheEl = document.getElementById("lab-avalanche");

    const outB = document.getElementById("lab-b-blind");
    const outCBlind = document.getElementById("lab-c-blind");
    const outDleqE = document.getElementById("lab-dleq-e");
    const outDleqS = document.getElementById("lab-dleq-s");
    const outMintK = document.getElementById("lab-mint-k");
    const outY = document.getElementById("lab-y");
    const outCUnblind = document.getElementById("lab-c-unblind");
    const outCDirect = document.getElementById("lab-c-direct");
    const outRFull = document.getElementById("lab-r-full");
    const proofJsonEl = document.getElementById("lab-proof-json");
    const verdictBox = document.getElementById("lab-verdict");
    const verdictBadge = document.getElementById("lab-verdict-badge");
    const verdictCopy = document.getElementById("lab-verdict-copy");
    const labSection = document.getElementById("blindfold-lab");
    const labCopyButtons = labSection instanceof HTMLElement
      ? Array.from(labSection.querySelectorAll(".copy-btn"))
      : [];

    if (!(secretInput instanceof HTMLInputElement) || !(rSlider instanceof HTMLInputElement)) {
      return { redraw: () => {} };
    }

    const FIELD_P = (1n << 256n) - (1n << 32n) - 977n;
    const GROUP_N = BigInt(
      "0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141",
    );
    const GEN_X = BigInt(
      "0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798",
    );
    const GEN_Y = BigInt(
      "0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8",
    );
    const GEN = Object.freeze({ x: GEN_X, y: GEN_Y });
    const MINT_PRIV_K = BigInt(
      "0x3a91c4e07f12854d6b2093a477d5c1e8b04296f3a81e72c5d49102b7e63a5c19",
    );
    const SQRT_EXP = (FIELD_P + 1n) >> 2n;
    const SCALAR_BITS_MAX = 256;
    const MOD_INV_STEPS_MAX = SCALAR_BITS_MAX * 4;
    const HASH_TO_CURVE_ATTEMPTS_MAX = 256;
    const DLEQ_NONCE_ATTEMPTS_MAX = 256;
    const SHA256_INPUT_BYTES_MAX = 4096;
    const SHA256_BLOCK_BYTES = 64;
    const AUDIT_RUNS_COUNT = 5;
    const TRAIL_POINTS_MAX = 10;
    const R_SLIDER_MIN = 1;
    const R_SLIDER_MAX = 999;
    const DEFAULT_LAB_SECRET = "serialmint";
    const HASH_TO_CURVE_DOMAIN = "Secp256k1_HashToCurve_Cashu_";
    const DLEQ_NONCE_DOMAIN = "Cashu_DLEQ_R_v1";
    const TEXT_ENCODER = new TextEncoder();

    assert(MINT_PRIV_K > 0n && MINT_PRIV_K < GROUP_N, "mint private scalar out of range");

    function mod(a, m) {
      assert(m > 0n, "modulus must be positive");
      const r = a % m;
      return r >= 0n ? r : r + m;
    }

    function modPow(base, exp, m) {
      assert(m > 0n, "modPow modulus must be positive");
      assert(exp >= 0n, "modPow exponent must be non-negative");
      let result = 1n;
      let b = mod(base, m);
      let e = exp;
      let steps = 0;
      while (e > 0n) {
        assert(steps < SCALAR_BITS_MAX, "modPow exponent exceeded 256 bits");
        if ((e & 1n) === 1n) {
          result = (result * b) % m;
        }
        b = (b * b) % m;
        e >>= 1n;
        steps += 1;
      }
      return result;
    }

    function modInv(a, m) {
      assert(m > 2n, "modInv modulus must exceed 2");
      const norm = mod(a, m);
      assert(norm !== 0n, "cannot invert zero modulo prime");
      let oldR = norm;
      let r = m;
      let oldS = 1n;
      let s = 0n;
      let steps = 0;
      while (r !== 0n) {
        assert(steps < MOD_INV_STEPS_MAX, "modInv exceeded iteration bound");
        const q = oldR / r;
        const nextR = oldR - q * r;
        oldR = r;
        r = nextR;
        const nextS = oldS - q * s;
        oldS = s;
        s = nextS;
        steps += 1;
      }
      assert(oldR === 1n, "modular inverse does not exist");
      const inv = mod(oldS, m);
      assert(inv > 0n, "modular inverse must be positive");
      assert((norm * inv) % m === 1n, "modular inverse verification failed");
      return inv;
    }

    function isPointOnCurve(pt) {
      if (pt === null) {
        return false;
      }
      if (pt.x < 0n || pt.x >= FIELD_P || pt.y < 0n || pt.y >= FIELD_P) {
        return false;
      }
      const lhs = mod(pt.y * pt.y, FIELD_P);
      const rhs = mod(modPow(pt.x, 3n, FIELD_P) + 7n, FIELD_P);
      return lhs === rhs;
    }

    assert(isPointOnCurve(GEN), "secp256k1 generator must lie on curve");

    function pointAdd(p1, p2) {
      if (p1 === null) {
        return p2;
      }
      if (p2 === null) {
        return p1;
      }
      if (p1.x === p2.x) {
        if (p1.y !== p2.y || p1.y === 0n) {
          return null;
        }
        const lam = mod(3n * p1.x * p1.x * modInv(2n * p1.y, FIELD_P), FIELD_P);
        const rx = mod(lam * lam - 2n * p1.x, FIELD_P);
        const ry = mod(lam * (p1.x - rx) - p1.y, FIELD_P);
        return { x: rx, y: ry };
      }
      const lam = mod((p2.y - p1.y) * modInv(p2.x - p1.x, FIELD_P), FIELD_P);
      const rx = mod(lam * lam - p1.x - p2.x, FIELD_P);
      const ry = mod(lam * (p1.x - rx) - p1.y, FIELD_P);
      return { x: rx, y: ry };
    }

    function pointNeg(pt) {
      if (pt === null) {
        return null;
      }
      return { x: pt.x, y: mod(-pt.y, FIELD_P) };
    }

    const JACOBIAN_INF = Object.freeze({ x: 0n, y: 1n, z: 0n });

    function assertJacobianPoint(pt) {
      assert(pt !== null && typeof pt === "object", "expected Jacobian point object");
      assert(pt.x >= 0n && pt.x < FIELD_P, "Jacobian x out of field range");
      assert(pt.y >= 0n && pt.y < FIELD_P, "Jacobian y out of field range");
      assert(pt.z >= 0n && pt.z < FIELD_P, "Jacobian z out of field range");
    }

    function jacobianDouble(pt) {
      assertJacobianPoint(pt);
      if (pt.z === 0n || pt.y === 0n) {
        return JACOBIAN_INF;
      }
      const x1 = pt.x;
      const y1 = pt.y;
      const z1 = pt.z;
      const a = mod(x1 * x1, FIELD_P);
      const b = mod(y1 * y1, FIELD_P);
      const c = mod(b * b, FIELD_P);
      const x1PlusB = x1 + b;
      const d = mod(2n * (x1PlusB * x1PlusB - a - c), FIELD_P);
      const e = mod(3n * a, FIELD_P);
      const f = mod(e * e, FIELD_P);
      const x3 = mod(f - 2n * d, FIELD_P);
      const y3 = mod(e * (d - x3) - 8n * c, FIELD_P);
      const z3 = mod(2n * y1 * z1, FIELD_P);
      assert(z3 !== 0n, "jacobianDouble produced zero z");
      return { x: x3, y: y3, z: z3 };
    }

    function jacobianAdd(p1, p2) {
      assertJacobianPoint(p1);
      assertJacobianPoint(p2);
      if (p1.z === 0n) {
        return p2.z === 0n ? JACOBIAN_INF : p2;
      }
      if (p2.z === 0n) {
        return p1;
      }
      const z1z1 = mod(p1.z * p1.z, FIELD_P);
      const z2z2 = mod(p2.z * p2.z, FIELD_P);
      const u1 = mod(p1.x * z2z2, FIELD_P);
      const u2 = mod(p2.x * z1z1, FIELD_P);
      const s1 = mod(p1.y * p2.z * z2z2, FIELD_P);
      const s2 = mod(p2.y * p1.z * z1z1, FIELD_P);
      const h = mod(u2 - u1, FIELD_P);
      const r = mod(s2 - s1, FIELD_P);
      if (h === 0n) {
        if (r === 0n) {
          return jacobianDouble(p1);
        }
        return JACOBIAN_INF;
      }
      const hh = mod(h * h, FIELD_P);
      const hhh = mod(h * hh, FIELD_P);
      const v = mod(u1 * hh, FIELD_P);
      const x3 = mod(r * r - hhh - 2n * v, FIELD_P);
      const y3 = mod(r * (v - x3) - s1 * hhh, FIELD_P);
      const z3 = mod(h * p1.z * p2.z, FIELD_P);
      assert(z3 !== 0n, "jacobianAdd produced zero z");
      return { x: x3, y: y3, z: z3 };
    }

    function jacobianToAffine(pt) {
      assertJacobianPoint(pt);
      if (pt.z === 0n) {
        return null;
      }
      const zInv = modInv(pt.z, FIELD_P);
      const zInv2 = mod(zInv * zInv, FIELD_P);
      const zInv3 = mod(zInv2 * zInv, FIELD_P);
      const affine = {
        x: mod(pt.x * zInv2, FIELD_P),
        y: mod(pt.y * zInv3, FIELD_P),
      };
      assert(isPointOnCurve(affine), "jacobian projection produced off-curve point");
      return affine;
    }

    function pointMul(scalar, pt) {
      assert(isPointOnCurve(pt), "cannot multiply point off secp256k1 curve");
      let k = mod(scalar, GROUP_N);
      let acc = JACOBIAN_INF;
      let addend = { x: pt.x, y: pt.y, z: 1n };
      let steps = 0;
      while (k > 0n) {
        assert(steps < SCALAR_BITS_MAX, "scalar multiplication exceeded 256 bits");
        if ((k & 1n) === 1n) {
          acc = jacobianAdd(acc, addend);
        }
        addend = jacobianDouble(addend);
        k >>= 1n;
        steps += 1;
      }
      return jacobianToAffine(acc);
    }

    function compressPoint(pt) {
      assert(pt !== null, "cannot compress point at infinity");
      const prefix = (pt.y & 1n) === 0n ? "02" : "03";
      return prefix + pt.x.toString(16).padStart(64, "0");
    }

    function uncompressPointBytes(pt) {
      assert(pt !== null, "cannot uncompress point at infinity");
      const out = new Uint8Array(65);
      out[0] = 0x04;
      let x = pt.x;
      let y = pt.y;
      for (let i = 31; i >= 0; i -= 1) {
        out[1 + i] = Number(x & 0xffn);
        out[33 + i] = Number(y & 0xffn);
        x >>= 8n;
        y >>= 8n;
      }
      return out;
    }

    function scalarToBytes(scalar) {
      assert(scalar > 0n && scalar < GROUP_N, "scalar out of secp256k1 order range");
      const out = new Uint8Array(32);
      let v = scalar;
      for (let i = 31; i >= 0; i -= 1) {
        out[i] = Number(v & 0xffn);
        v >>= 8n;
      }
      return out;
    }

    function hexFromBytes(bytes) {
      let out = "";
      for (let i = 0; i < bytes.length; i += 1) {
        out += bytes[i].toString(16).padStart(2, "0");
      }
      return out;
    }

    function bytesToBigInt(bytes) {
      assert(bytes.length === 32, "expected 32-byte big-endian scalar");
      return BigInt(`0x${hexFromBytes(bytes)}`);
    }

    function concatBytes(parts) {
      let total = 0;
      for (let i = 0; i < parts.length; i += 1) {
        total += parts[i].length;
      }
      assert(total <= SHA256_INPUT_BYTES_MAX, "byte concatenation exceeded cap");
      const out = new Uint8Array(total);
      let offset = 0;
      for (let i = 0; i < parts.length; i += 1) {
        out.set(parts[i], offset);
        offset += parts[i].length;
      }
      return out;
    }

    function buildSha256Tables() {
      const primes = [];
      for (let candidate = 2; primes.length < 64 && candidate < 400; candidate += 1) {
        let isPrime = true;
        for (let d = 2; d * d <= candidate; d += 1) {
          if (candidate % d === 0) {
            isPrime = false;
            break;
          }
        }
        if (isPrime) {
          primes.push(candidate);
        }
      }
      assert(primes.length === 64, "expected 64 primes for SHA-256 constants");
      const k = new Uint32Array(64);
      const h0 = new Uint32Array(8);
      for (let i = 0; i < 64; i += 1) {
        const fracCube = Math.cbrt(primes[i]) % 1;
        k[i] = Math.floor(fracCube * 0x100000000) >>> 0;
        if (i < 8) {
          const fracSq = Math.sqrt(primes[i]) % 1;
          h0[i] = Math.floor(fracSq * 0x100000000) >>> 0;
        }
      }
      return { k, h0 };
    }

    let sha256Tables = null;

    function rotr32(value, bits) {
      return ((value >>> bits) | (value << (32 - bits))) >>> 0;
    }

    function sha256BytesSync(input) {
      assert(input instanceof Uint8Array, "sha256 input must be Uint8Array");
      assert(input.length <= SHA256_INPUT_BYTES_MAX, "sha256 input exceeded cap");
      if (sha256Tables === null) {
        sha256Tables = buildSha256Tables();
      }
      const paddedLen = Math.ceil((input.length + 9) / SHA256_BLOCK_BYTES) * SHA256_BLOCK_BYTES;
      const buf = new Uint8Array(paddedLen);
      buf.set(input, 0);
      buf[input.length] = 0x80;
      const view = new DataView(buf.buffer);
      view.setUint32(paddedLen - 4, (input.length * 8) >>> 0, false);

      let h0 = sha256Tables.h0[0];
      let h1 = sha256Tables.h0[1];
      let h2 = sha256Tables.h0[2];
      let h3 = sha256Tables.h0[3];
      let h4 = sha256Tables.h0[4];
      let h5 = sha256Tables.h0[5];
      let h6 = sha256Tables.h0[6];
      let h7 = sha256Tables.h0[7];
      const w = new Uint32Array(64);
      const kTable = sha256Tables.k;

      for (let offset = 0; offset < paddedLen; offset += SHA256_BLOCK_BYTES) {
        for (let i = 0; i < 16; i += 1) {
          w[i] = view.getUint32(offset + i * 4, false);
        }
        for (let i = 16; i < 64; i += 1) {
          const s0 = rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >>> 3);
          const s1 = rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >>> 10);
          w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
        }
        let a = h0;
        let b = h1;
        let c = h2;
        let d = h3;
        let e = h4;
        let f = h5;
        let g = h6;
        let h = h7;
        for (let i = 0; i < 64; i += 1) {
          const s1 = rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25);
          const ch = (e & f) ^ (~e & g);
          const temp1 = (h + s1 + ch + kTable[i] + w[i]) >>> 0;
          const s0 = rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22);
          const maj = (a & b) ^ (a & c) ^ (b & c);
          const temp2 = (s0 + maj) >>> 0;
          h = g;
          g = f;
          f = e;
          e = (d + temp1) >>> 0;
          d = c;
          c = b;
          b = a;
          a = (temp1 + temp2) >>> 0;
        }
        h0 = (h0 + a) >>> 0;
        h1 = (h1 + b) >>> 0;
        h2 = (h2 + c) >>> 0;
        h3 = (h3 + d) >>> 0;
        h4 = (h4 + e) >>> 0;
        h5 = (h5 + f) >>> 0;
        h6 = (h6 + g) >>> 0;
        h7 = (h7 + h) >>> 0;
      }

      const out = new Uint8Array(32);
      const outView = new DataView(out.buffer);
      outView.setUint32(0, h0, false);
      outView.setUint32(4, h1, false);
      outView.setUint32(8, h2, false);
      outView.setUint32(12, h3, false);
      outView.setUint32(16, h4, false);
      outView.setUint32(20, h5, false);
      outView.setUint32(24, h6, false);
      outView.setUint32(28, h7, false);
      return out;
    }

    async function sha256Bytes(bytes) {
      assert(bytes instanceof Uint8Array, "sha256Bytes expects Uint8Array");
      assert(bytes.length <= SHA256_INPUT_BYTES_MAX, "sha256Bytes input exceeded cap");
      if (window.crypto && window.crypto.subtle) {
        const digest = await window.crypto.subtle.digest("SHA-256", bytes);
        return new Uint8Array(digest);
      }
      return sha256BytesSync(bytes);
    }

    async function hmacSha256Bytes(keyBytes, messageBytes) {
      assert(keyBytes.length <= SHA256_BLOCK_BYTES, "HMAC key must fit one SHA-256 block");
      const iPad = new Uint8Array(SHA256_BLOCK_BYTES);
      const oPad = new Uint8Array(SHA256_BLOCK_BYTES);
      iPad.fill(0x36);
      oPad.fill(0x5c);
      for (let i = 0; i < keyBytes.length; i += 1) {
        iPad[i] ^= keyBytes[i];
        oPad[i] ^= keyBytes[i];
      }
      const inner = await sha256Bytes(concatBytes([iPad, messageBytes]));
      return sha256Bytes(concatBytes([oPad, inner]));
    }

    async function sha256HexText(text) {
      const digest = await sha256Bytes(TEXT_ENCODER.encode(text));
      return hexFromBytes(digest);
    }

    async function hashToCurve(secret) {
      const domainBytes = TEXT_ENCODER.encode(HASH_TO_CURVE_DOMAIN);
      const secretBytes = TEXT_ENCODER.encode(secret);
      const msgHash = await sha256Bytes(concatBytes([domainBytes, secretBytes]));
      const roundInput = new Uint8Array(36);
      roundInput.set(msgHash, 0);
      const roundView = new DataView(roundInput.buffer);

      for (let counter = 0; counter < HASH_TO_CURVE_ATTEMPTS_MAX; counter += 1) {
        roundView.setUint32(32, counter, true);
        const digest = await sha256Bytes(roundInput);
        const x = bytesToBigInt(digest);
        if (x >= FIELD_P) {
          continue;
        }
        const rhs = mod(modPow(x, 3n, FIELD_P) + 7n, FIELD_P);
        const y = modPow(rhs, SQRT_EXP, FIELD_P);
        if (mod(y * y, FIELD_P) === rhs) {
          const evenY = (y & 1n) === 0n ? y : FIELD_P - y;
          const pt = { x, y: evenY };
          assert((pt.y & 1n) === 0n, "hash_to_curve point must have even y");
          return pt;
        }
      }
      return null;
    }

    async function hashDleqChallenge(r1, r2, pubK, cBlind) {
      const hex = hexFromBytes(uncompressPointBytes(r1))
        + hexFromBytes(uncompressPointBytes(r2))
        + hexFromBytes(uncompressPointBytes(pubK))
        + hexFromBytes(uncompressPointBytes(cBlind));
      assert(hex.length === 520, "NUT-12 hash_e input must be 520 lowercase hex chars");
      return sha256Bytes(TEXT_ENCODER.encode(hex));
    }

    async function deriveDleqNonce(secretKeyBytes, pubK, bBlind, cBlind) {
      const domainBytes = TEXT_ENCODER.encode(DLEQ_NONCE_DOMAIN);
      const msg = new Uint8Array(domainBytes.length + 65 * 3 + 1);
      msg.set(domainBytes, 0);
      msg.set(uncompressPointBytes(pubK), domainBytes.length);
      msg.set(uncompressPointBytes(bBlind), domainBytes.length + 65);
      msg.set(uncompressPointBytes(cBlind), domainBytes.length + 130);

      for (let counter = 0; counter < DLEQ_NONCE_ATTEMPTS_MAX; counter += 1) {
        msg[msg.length - 1] = counter;
        const digest = await hmacSha256Bytes(secretKeyBytes, msg);
        const candidate = bytesToBigInt(digest);
        if (candidate > 0n && candidate < GROUP_N) {
          return candidate;
        }
      }
      return null;
    }

    function hexAngle(hex) {
      assert(hex.length === 66, "compressed point hex must be 66 chars");
      const top = parseInt(hex.slice(2, 10), 16);
      assert(Number.isFinite(top), "invalid hex angle slice");
      return (top / 0xffffffff) * Math.PI * 2;
    }

    function hexRadius(hex) {
      assert(hex.length === 66, "compressed point hex must be 66 chars");
      const mid = parseInt(hex.slice(10, 18), 16);
      assert(Number.isFinite(mid), "invalid hex radius slice");
      return 0.42 + (mid / 0xffffffff) * 0.46;
    }

    function bitDiff(hexA, hexB) {
      assert(hexA.length === 66 && hexB.length === 66, "bitDiff expects 66-char compressed hex");
      let x = BigInt(`0x${hexA.slice(2)}`) ^ BigInt(`0x${hexB.slice(2)}`);
      let count = 0;
      let steps = 0;
      while (x > 0n) {
        assert(steps < SCALAR_BITS_MAX, "bitDiff exceeded 256 bits");
        count += Number(x & 1n);
        x >>= 1n;
        steps += 1;
      }
      assert(count >= 0 && count <= SCALAR_BITS_MAX, "bitDiff count out of bounds");
      return count;
    }

    const mintKeyBytes = scalarToBytes(MINT_PRIV_K);
    let mintPubK = null;
    function getMintPubK() {
      if (mintPubK === null) {
        mintPubK = pointMul(MINT_PRIV_K, GEN);
        assert(isPointOnCurve(mintPubK), "mint public key must lie on curve");
      }
      return mintPubK;
    }

    const LAB_STATES = Object.freeze({
      PENDING: "pending",
      VERIFIED: "verified",
      MISMATCH: "mismatch",
      ERROR: "error",
    });
    const HEX_PENDING_TEXT = "Computing…";
    const HEX_UNAVAILABLE_TEXT = "Unavailable";
    const AUDIT_PENDING_STATUS = "PENDING AUDIT";
    const AUDIT_PASS_STATUS = "5 DISTINCT B_ · ALL 5 UNBLIND TO IDENTICAL C";
    const AUDIT_FAIL_STATUS = "AUDIT VERIFICATION FAILED";
    const AUDIT_STALE_STATUS = "SNAPSHOT STALE · LIVE r CHANGED (CLICK ANY ROW TO REPLAY)";
    const VERDICT_PENDING_BADGE = "PENDING VERIFICATION";
    const VERDICT_PENDING_COPY =
      "Computing secp256k1 blind signature and DLEQ proof in browser…";

    let labState = Object.freeze({ status: LAB_STATES.PENDING, reason: "" });
    let prevBHex = "";
    const trailB = [];

    function drawLabCanvas() {
      if (!(labCanvas instanceof HTMLCanvasElement)) {
        return;
      }
      const ctx = labCanvas.getContext("2d");
      if (ctx === null) {
        return;
      }
      const pal = getPalette();
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const W = 600;
      const H = 340;
      const targetW = Math.round(W * dpr);
      const targetH = Math.round(H * dpr);
      if (labCanvas.width !== targetW || labCanvas.height !== targetH) {
        labCanvas.width = targetW;
        labCanvas.height = targetH;
      }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, W, H);

      const leftX = 160;
      const rightX = 440;
      const cy = 172;
      const rad = 112;

      ctx.strokeStyle = pal.lineStrong;
      ctx.lineWidth = 1.2;
      ctx.setLineDash([4, 6]);
      ctx.beginPath();
      ctx.moveTo(W * 0.5, 22);
      ctx.lineTo(W * 0.5, H - 22);
      ctx.stroke();
      ctx.setLineDash([]);

      for (const [cx, label, accent] of [
        [leftX, "WALLET · INVARIANT", pal.mint],
        [rightX, "MINT · SCATTERS WITH r", pal.brassBright],
      ]) {
        ctx.strokeStyle = pal.line;
        ctx.lineWidth = 1;
        for (const mult of [0.36, 0.68, 1]) {
          ctx.beginPath();
          ctx.arc(cx, cy, rad * mult, 0, Math.PI * 2);
          ctx.stroke();
        }
        ctx.beginPath();
        ctx.moveTo(cx - rad - 10, cy);
        ctx.lineTo(cx + rad + 10, cy);
        ctx.moveTo(cx, cy - rad - 10);
        ctx.lineTo(cx, cy + rad + 10);
        ctx.stroke();

        ctx.fillStyle = accent;
        ctx.font = '600 10.5px "Geist Mono", monospace';
        ctx.textAlign = "center";
        ctx.textBaseline = "alphabetic";
        ctx.fillText(label, cx, 26);
      }

      if (
        !labState
        || (labState.status !== LAB_STATES.VERIFIED && labState.status !== LAB_STATES.MISMATCH)
      ) {
        return;
      }

      const activeResult = labState.result;
      const yAng = hexAngle(activeResult.hexY);
      const yRad = rad * 0.44;
      const yPt = { x: leftX + Math.cos(yAng) * yRad, y: cy + Math.sin(yAng) * yRad };

      const cAng = hexAngle(activeResult.hexC);
      const sepAng = Math.abs(Math.atan2(Math.sin(cAng - yAng), Math.cos(cAng - yAng))) < 0.55
        ? yAng + 1.15
        : cAng;
      const cRad = rad * 0.82;
      const cPt = { x: leftX + Math.cos(sepAng) * cRad, y: cy + Math.sin(sepAng) * cRad };

      const bAng = hexAngle(activeResult.hexB);
      const bRad = rad * 0.78;
      const bPt = { x: rightX + Math.cos(bAng) * bRad, y: cy + Math.sin(bAng) * bRad };

      const cbAng = hexAngle(activeResult.hexCBlind);
      const cbSep = Math.abs(Math.atan2(Math.sin(cbAng - bAng), Math.cos(cbAng - bAng))) < 0.55
        ? bAng + 1.25
        : cbAng;
      const cbRad = rad * 0.44;
      const cbPt = { x: rightX + Math.cos(cbSep) * cbRad, y: cy + Math.sin(cbSep) * cbRad };

      for (let i = 0; i < trailB.length; i += 1) {
        const item = trailB[i];
        const a = hexAngle(item);
        const d = hexRadius(item) * rad;
        const tx = rightX + Math.cos(a) * d;
        const ty = cy + Math.sin(a) * d;
        ctx.beginPath();
        ctx.arc(tx, ty, 3.2, 0, Math.PI * 2);
        ctx.fillStyle = pal.brass;
        ctx.globalAlpha = 0.16 + (i / Math.max(1, trailB.length)) * 0.4;
        ctx.fill();
      }
      ctx.globalAlpha = 1;

      ctx.strokeStyle = pal.brassSoft;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.moveTo(yPt.x, yPt.y);
      ctx.quadraticCurveTo(W * 0.5, cy - 86, bPt.x, bPt.y);
      ctx.stroke();

      ctx.strokeStyle = pal.mintSoft;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.moveTo(cbPt.x, cbPt.y);
      ctx.quadraticCurveTo(W * 0.5, cy + 86, cPt.x, cPt.y);
      ctx.stroke();

      function plotNode(pt, label, color, ring, centerX) {
        if (ring) {
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, 13, 0, Math.PI * 2);
          ctx.strokeStyle = color;
          ctx.globalAlpha = 0.45;
          ctx.lineWidth = 1.4;
          ctx.stroke();
          ctx.globalAlpha = 1;
        }
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, 5.5, 0, Math.PI * 2);
        ctx.fillStyle = color;
        ctx.fill();
        ctx.fillStyle = pal.ink;
        ctx.font = '600 11px "Geist Mono", monospace';
        const alignRight = pt.x > centerX;
        ctx.textAlign = alignRight ? "right" : "left";
        ctx.textBaseline = "middle";
        ctx.fillText(label, alignRight ? pt.x - 10 : pt.x + 10, pt.y);
      }

      plotNode(yPt, "Y", pal.mint, false, leftX);
      plotNode(cPt, "C = k·Y", pal.mint, true, leftX);
      plotNode(bPt, "B_", pal.brassBright, true, rightX);
      plotNode(cbPt, "C_", pal.brass, false, rightX);
    }

    const SAMPLE_SECRETS = Object.freeze([
      "satoshi-1024-blind-note",
      "chaum-1982-unlinkable",
      "serializable-pg18-proof",
      "bolt11-lnd-preimage-7f",
      "dleq-offline-verified",
    ]);

    let runGeneration = 0;
    let cachedSecretEntry = null;

    async function computeTuple(secret, rSeed) {
      const pubK = getMintPubK();
      const rHex = await sha256HexText(`serialmint-blind-r:${rSeed}`);
      const rScalar = mod(BigInt(`0x${rHex}`), GROUP_N - 1n) + 1n;

      const cachedSecret = cachedSecretEntry !== null && cachedSecretEntry.secret === secret
        ? cachedSecretEntry
        : null;
      const yPoint = cachedSecret !== null ? cachedSecret.yPoint : await hashToCurve(secret);
      if (yPoint === null) {
        return Object.freeze({ ok: false, reason: "hash_to_curve exhausted attempts" });
      }
      const rG = pointMul(rScalar, GEN);
      const bBlind = pointAdd(yPoint, rG);
      if (bBlind === null) {
        return Object.freeze({ ok: false, reason: "blinding produced point at infinity" });
      }
      const cBlind = pointMul(MINT_PRIV_K, bBlind);
      if (cBlind === null) {
        return Object.freeze({ ok: false, reason: "blind signing produced point at infinity" });
      }

      const rK = pointMul(rScalar, pubK);
      const cUnblind = pointAdd(cBlind, pointNeg(rK));
      const cDirect = cachedSecret !== null
        ? cachedSecret.cDirect
        : pointMul(MINT_PRIV_K, yPoint);
      if (cUnblind === null || cDirect === null) {
        return Object.freeze({ ok: false, reason: "unblinding produced point at infinity" });
      }
      if (cachedSecret === null) {
        cachedSecretEntry = Object.freeze({ secret, yPoint, cDirect });
      }

      const dleqNonce = await deriveDleqNonce(mintKeyBytes, pubK, bBlind, cBlind);
      if (dleqNonce === null) {
        return Object.freeze({ ok: false, reason: "DLEQ nonce derivation exhausted" });
      }
      const r1 = pointMul(dleqNonce, GEN);
      const r2 = pointMul(dleqNonce, bBlind);
      if (r1 === null || r2 === null) {
        return Object.freeze({ ok: false, reason: "DLEQ nonce point at infinity" });
      }
      const eBytes = await hashDleqChallenge(r1, r2, pubK, cBlind);
      const eScalar = bytesToBigInt(eBytes);
      if (eScalar === 0n || eScalar >= GROUP_N) {
        return Object.freeze({ ok: false, reason: "DLEQ challenge outside scalar field" });
      }
      const sScalar = mod(dleqNonce + eScalar * MINT_PRIV_K, GROUP_N);
      if (sScalar === 0n) {
        return Object.freeze({ ok: false, reason: "DLEQ response scalar is zero" });
      }

      const vR1 = pointAdd(pointMul(sScalar, GEN), pointNeg(pointMul(eScalar, pubK)));
      const vR2 = pointAdd(pointMul(sScalar, bBlind), pointNeg(pointMul(eScalar, cBlind)));
      if (vR1 === null || vR2 === null) {
        return Object.freeze({ ok: false, reason: "DLEQ verification produced infinity" });
      }
      const checkEBytes = await hashDleqChallenge(vR1, vR2, pubK, cBlind);
      const eHex = hexFromBytes(eBytes);
      const sHex = hexFromBytes(scalarToBytes(sScalar));
      const rScalarHex = hexFromBytes(scalarToBytes(rScalar));
      const checkEHex = hexFromBytes(checkEBytes);
      const hexK = compressPoint(pubK);
      const hexY = compressPoint(yPoint);
      const hexB = compressPoint(bBlind);
      const hexCBlind = compressPoint(cBlind);
      const hexC = compressPoint(cUnblind);
      const hexCDirect = compressPoint(cDirect);
      assert(rScalarHex.length === 64, "blinding factor hex must be 64 chars");
      assert(sHex.length === 64, "DLEQ response hex must be 64 chars");
      assert(hexK.length === 66, "compressed mint key must be 66 chars");
      const matches = hexC === hexCDirect && checkEHex === eHex;

      return Object.freeze({
        ok: true,
        secret,
        rScalar,
        rHex: rScalarHex,
        hexK,
        hexY,
        hexB,
        hexCBlind,
        hexC,
        hexCDirect,
        eHex,
        sHex,
        matches,
      });
    }

    function setHexFields(values) {
      if (outB) {
        outB.textContent = values.b;
      }
      if (outCBlind) {
        outCBlind.textContent = values.cBlind;
      }
      if (outDleqE) {
        outDleqE.textContent = values.dleqE;
      }
      if (outDleqS) {
        outDleqS.textContent = values.dleqS;
      }
      if (outMintK) {
        outMintK.textContent = values.mintK;
      }
      if (outY) {
        outY.textContent = values.y;
      }
      if (outCUnblind) {
        outCUnblind.textContent = values.cUnblind;
      }
      if (outCDirect) {
        outCDirect.textContent = values.cDirect;
      }
      if (outRFull) {
        outRFull.textContent = values.rFull;
      }
    }

    function fillHexFields(placeholder) {
      setHexFields({
        b: placeholder,
        cBlind: placeholder,
        dleqE: placeholder,
        dleqS: placeholder,
        mintK: placeholder,
        y: placeholder,
        cUnblind: placeholder,
        cDirect: placeholder,
        rFull: placeholder,
      });
    }

    function setLabCopyButtonsEnabled(enabled) {
      for (let i = 0; i < labCopyButtons.length; i += 1) {
        const btn = labCopyButtons[i];
        if (btn instanceof HTMLButtonElement) {
          btn.disabled = !enabled;
        }
      }
    }

    function buildProofJson(result) {
      return JSON.stringify(
        {
          secret: result.secret,
          r: result.rHex,
          K: result.hexK,
          Y: result.hexY,
          B_: result.hexB,
          C_: result.hexCBlind,
          C: result.hexC,
          e: result.eHex,
          s: result.sHex,
          curve: "secp256k1",
        },
        null,
        2,
      );
    }

    function renderVerdict(status, badgeText, copyText) {
      if (verdictBox) {
        verdictBox.classList.toggle("is-pending", status === LAB_STATES.PENDING);
        verdictBox.classList.toggle(
          "is-error",
          status === LAB_STATES.ERROR || status === LAB_STATES.MISMATCH,
        );
      }
      if (verdictBadge) {
        verdictBadge.textContent = badgeText;
      }
      if (verdictCopy) {
        verdictCopy.textContent = copyText;
      }
    }

    let auditSnapshot = null;

    function syncAuditRowSelection(activeIndex) {
      if (!(auditRows instanceof HTMLElement)) {
        return;
      }
      const buttons = auditRows.querySelectorAll(".audit-row-btn");
      for (let i = 0; i < buttons.length; i += 1) {
        const btn = buttons[i];
        if (btn instanceof HTMLButtonElement) {
          const isActive = i === activeIndex;
          btn.classList.toggle("is-active", isActive);
          btn.setAttribute("aria-pressed", isActive ? "true" : "false");
        }
      }
    }

    function syncAuditStatusDisplay() {
      if (auditLog instanceof HTMLElement) {
        auditLog.classList.toggle("is-stale", auditSnapshot !== null && auditSnapshot.isStale);
      }
      if (!(auditStatus instanceof HTMLElement)) {
        return;
      }
      if (auditSnapshot === null) {
        auditStatus.classList.remove("is-error", "is-stale");
        auditStatus.textContent = AUDIT_PENDING_STATUS;
        return;
      }
      if (auditSnapshot.isStale) {
        auditStatus.classList.remove("is-error");
        auditStatus.classList.add("is-stale");
        auditStatus.textContent = AUDIT_STALE_STATUS;
        return;
      }
      auditStatus.classList.remove("is-stale");
      auditStatus.classList.toggle("is-error", !auditSnapshot.passed);
      auditStatus.textContent = auditSnapshot.passed ? AUDIT_PASS_STATUS : AUDIT_FAIL_STATUS;
    }

    function markAuditLogStale() {
      if (auditSnapshot === null || !(auditLog instanceof HTMLElement) || auditLog.hidden) {
        return;
      }
      auditSnapshot.activeIndex = -1;
      auditSnapshot.isStale = true;
      syncAuditRowSelection(-1);
      syncAuditStatusDisplay();
    }

    function resetAuditLog() {
      auditSnapshot = null;
      if (auditLog instanceof HTMLElement) {
        auditLog.classList.remove("is-stale");
        auditLog.hidden = true;
      }
      if (auditRows instanceof HTMLElement) {
        auditRows.textContent = "";
      }
      syncAuditStatusDisplay();
    }

    function renderLabState(nextState) {
      assert(
        nextState.status === LAB_STATES.PENDING
          || nextState.status === LAB_STATES.VERIFIED
          || nextState.status === LAB_STATES.MISMATCH
          || nextState.status === LAB_STATES.ERROR,
        "unexpected blindfold lab state",
      );
      labState = nextState;
      drawLabCanvas();

      if (nextState.status === LAB_STATES.PENDING) {
        if (avalancheEl) {
          avalancheEl.textContent = "READY · 256-BIT CURVE";
        }
        if (rValEl) {
          rValEl.textContent = `r = ${HEX_PENDING_TEXT}`;
        }
        if (proofJsonEl) {
          proofJsonEl.textContent = "";
        }
        fillHexFields(HEX_PENDING_TEXT);
        setLabCopyButtonsEnabled(false);
        renderVerdict(LAB_STATES.PENDING, VERDICT_PENDING_BADGE, VERDICT_PENDING_COPY);
        return;
      }

      if (nextState.status === LAB_STATES.ERROR) {
        if (avalancheEl) {
          avalancheEl.textContent = "VERIFICATION HALTED";
        }
        if (rValEl) {
          rValEl.textContent = `r = ${HEX_UNAVAILABLE_TEXT}`;
        }
        if (proofJsonEl) {
          proofJsonEl.textContent = "";
        }
        fillHexFields(HEX_UNAVAILABLE_TEXT);
        setLabCopyButtonsEnabled(false);
        renderVerdict(LAB_STATES.ERROR, "COMPUTATION FAILED", nextState.reason);
        return;
      }

      const { result, flipped } = nextState;
      const isVerified = nextState.status === LAB_STATES.VERIFIED;
      if (avalancheEl) {
        avalancheEl.textContent = flipped > 0
          ? `${flipped}/256 BITS FLIPPED (${((flipped / 256) * 100).toFixed(1)}%)`
          : "SECP256K1 ACTIVE · DRAG r";
      }
      if (rValEl) {
        rValEl.textContent = `r = 0x${result.rHex.slice(0, 12)}…`;
      }
      setHexFields({
        b: result.hexB,
        cBlind: result.hexCBlind,
        dleqE: result.eHex,
        dleqS: result.sHex,
        mintK: result.hexK,
        y: result.hexY,
        cUnblind: result.hexC,
        cDirect: result.hexCDirect,
        rFull: result.rHex,
      });
      if (proofJsonEl) {
        proofJsonEl.textContent = buildProofJson(result);
      }
      setLabCopyButtonsEnabled(true);
      renderVerdict(
        nextState.status,
        isVerified ? "VERIFIED ON SECP256K1" : "VERIFICATION MISMATCH",
        isVerified
          ? "C === k·Y bit-for-bit identical · DLEQ (e, s) verified offline"
          : "Signature or DLEQ verification failed",
      );
    }

    function applyLabPending() {
      renderLabState(Object.freeze({ status: LAB_STATES.PENDING, reason: "" }));
    }

    function applyLabFailure(reason) {
      prevBHex = "";
      trailB.length = 0;
      resetAuditLog();
      renderLabState(Object.freeze({ status: LAB_STATES.ERROR, reason }));
    }

    function applyLabResult(result, flipped) {
      if (!result.ok) {
        applyLabFailure(result.reason);
        return;
      }
      const status = result.matches ? LAB_STATES.VERIFIED : LAB_STATES.MISMATCH;
      renderLabState(Object.freeze({ status, result, flipped }));
    }

    function parseLabSecret(rawValue) {
      assert(typeof rawValue === "string", "secret input value must be a string");
      const trimmed = rawValue.trim();
      if (trimmed.length === 0) {
        return Object.freeze({ kind: "default", value: DEFAULT_LAB_SECRET });
      }
      return Object.freeze({ kind: "custom", value: trimmed });
    }

    function syncSecretHint(parsedSecret) {
      assert(
        parsedSecret.kind === "default" || parsedSecret.kind === "custom",
        "unexpected parsed secret kind",
      );
      if (!(secretHint instanceof HTMLElement)) {
        return;
      }
      const nextHidden = parsedSecret.kind !== "default";
      const nextText = parsedSecret.kind === "default"
        ? `Empty secret: using default "${DEFAULT_LAB_SECRET}"`
        : "";
      if (secretHint.hidden !== nextHidden) {
        secretHint.hidden = nextHidden;
      }
      if (secretHint.textContent !== nextText) {
        secretHint.textContent = nextText;
      }
    }

    function readLabSecret() {
      const parsed = parseLabSecret(secretInput.value || "");
      syncSecretHint(parsed);
      assert(parsed.value.length > 0, "resolved lab secret must be non-empty");
      return parsed.value;
    }

    let activeSecret = readLabSecret();
    let recomputeRafId = null;
    let activeAuditGeneration = null;
    const auditIdleLabel = btnAudit instanceof HTMLButtonElement
      ? ((btnAudit.textContent || "").trim() || "Run 5× unlinkability audit")
      : "";

    function sampleAuditSliderValues(count) {
      const span = R_SLIDER_MAX - R_SLIDER_MIN + 1;
      assert(count > 0 && count <= span, "audit sample count out of slider range");
      const selected = [];
      const seen = new Set();
      const maxAttempts = count * 16;
      for (let attempt = 0; attempt < maxAttempts && selected.length < count; attempt += 1) {
        const candidate = Math.floor(Math.random() * span) + R_SLIDER_MIN;
        if (!seen.has(candidate)) {
          seen.add(candidate);
          selected.push(candidate);
        }
      }
      for (
        let fallback = R_SLIDER_MIN;
        fallback <= R_SLIDER_MAX && selected.length < count;
        fallback += 1
      ) {
        if (!seen.has(fallback)) {
          seen.add(fallback);
          selected.push(fallback);
        }
      }
      assert(selected.length === count, "failed to sample distinct audit slider values");
      return selected;
    }

    function syncActiveSecret() {
      const secret = readLabSecret();
      if (secret !== activeSecret) {
        activeSecret = secret;
        prevBHex = "";
        trailB.length = 0;
        resetAuditLog();
      }
      return secret;
    }

    function labShowsSecret(secret) {
      return (labState.status === LAB_STATES.VERIFIED || labState.status === LAB_STATES.MISMATCH)
        && labState.result.secret === secret;
    }

    function syncAuditButton() {
      if (!(btnAudit instanceof HTMLButtonElement)) {
        return;
      }
      const busy = activeAuditGeneration !== null;
      btnAudit.disabled = busy;
      if (busy) {
        btnAudit.setAttribute("aria-busy", "true");
        btnAudit.textContent = "Running 5× audit…";
      } else {
        btnAudit.removeAttribute("aria-busy");
        btnAudit.textContent = auditIdleLabel;
      }
    }

    function cancelActiveAudit() {
      if (activeAuditGeneration !== null) {
        runGeneration += 1;
        activeAuditGeneration = null;
        syncAuditButton();
      }
    }

    function cancelPendingRecompute() {
      if (recomputeRafId !== null) {
        if (typeof window.cancelAnimationFrame === "function") {
          window.cancelAnimationFrame(recomputeRafId);
        }
        recomputeRafId = null;
      }
    }

    function nextPaint() {
      return new Promise((resolve) => {
        window.requestAnimationFrame(() => {
          window.setTimeout(resolve, 0);
        });
      });
    }

    function runRecompute() {
      cancelPendingRecompute();
      cancelActiveAudit();
      runGeneration += 1;
      const gen = runGeneration;
      const secret = syncActiveSecret();
      const sliderVal = String(rSlider.value || "317");
      computeTuple(secret, sliderVal).then((result) => {
        if (gen !== runGeneration) {
          return;
        }
        if (!result.ok) {
          applyLabFailure(result.reason);
          return;
        }
        const flipped = prevBHex ? bitDiff(prevBHex, result.hexB) : 0;
        prevBHex = result.hexB;
        trailB.push(result.hexB);
        if (trailB.length > TRAIL_POINTS_MAX) {
          trailB.shift();
        }
        applyLabResult(result, flipped);
      }).catch(() => {
        if (gen === runGeneration) {
          applyLabFailure("Unexpected cryptographic prover error");
        }
      });
    }

    function scheduleRecompute() {
      if (typeof window.requestAnimationFrame !== "function") {
        runRecompute();
        return;
      }
      if (recomputeRafId !== null) {
        return;
      }
      const frameId = window.requestAnimationFrame(() => {
        recomputeRafId = null;
        runRecompute();
      });
      assert(Number.isInteger(frameId) && frameId > 0, "expected positive rAF handle");
      recomputeRafId = frameId;
    }

    secretInput.addEventListener("input", () => {
      cancelActiveAudit();
      scheduleRecompute();
    });

    rSlider.addEventListener("input", () => {
      cancelActiveAudit();
      markAuditLogStale();
      scheduleRecompute();
    });

    if (btnRandSecret instanceof HTMLButtonElement) {
      let secretIdx = 1;
      btnRandSecret.addEventListener("click", () => {
        const suffix = Math.floor(Math.random() * 900 + 100);
        secretInput.value = `${SAMPLE_SECRETS[secretIdx % SAMPLE_SECRETS.length]}-${suffix}`;
        secretIdx += 1;
        runRecompute();
      });
    }

    if (btnRandR instanceof HTMLButtonElement) {
      btnRandR.addEventListener("click", () => {
        const current = Number(rSlider.value);
        const span = R_SLIDER_MAX - R_SLIDER_MIN + 1;
        let next = Math.floor(Math.random() * span) + R_SLIDER_MIN;
        if (next === current) {
          next = current < R_SLIDER_MAX ? current + 1 : R_SLIDER_MIN;
        }
        assert(next >= R_SLIDER_MIN && next <= R_SLIDER_MAX, "random r out of slider bounds");
        rSlider.value = String(next);
        markAuditLogStale();
        runRecompute();
      });
    }

    if (btnAuditDismiss instanceof HTMLButtonElement) {
      btnAuditDismiss.addEventListener("click", () => {
        const focusWasInside = auditLog instanceof HTMLElement
          && document.activeElement instanceof Node
          && auditLog.contains(document.activeElement);
        resetAuditLog();
        if (focusWasInside && btnAudit instanceof HTMLButtonElement) {
          btnAudit.focus();
        }
      });
    }

    if (auditRows instanceof HTMLElement) {
      auditRows.addEventListener("click", (event) => {
        if (auditSnapshot === null || !(event.target instanceof Element)) {
          return;
        }
        const rowBtn = event.target.closest(".audit-row-btn");
        if (!(rowBtn instanceof HTMLButtonElement)) {
          return;
        }
        const index = Number.parseInt(rowBtn.dataset.auditIndex || "", 10);
        if (
          !Number.isInteger(index)
          || index < 0
          || index >= auditSnapshot.entries.length
        ) {
          return;
        }
        cancelPendingRecompute();
        cancelActiveAudit();
        runGeneration += 1;
        const entry = auditSnapshot.entries[index];
        rSlider.value = String(entry.seed);
        auditSnapshot.activeIndex = index;
        auditSnapshot.isStale = false;
        syncAuditRowSelection(index);
        syncAuditStatusDisplay();
        const flipped = prevBHex ? bitDiff(prevBHex, entry.result.hexB) : 0;
        prevBHex = entry.result.hexB;
        applyLabResult(entry.result, flipped);
      });
    }

    if (
      btnAudit instanceof HTMLButtonElement
      && auditLog instanceof HTMLElement
      && auditRows instanceof HTMLElement
    ) {
      btnAudit.addEventListener("click", () => {
        if (activeAuditGeneration !== null) {
          return;
        }
        cancelPendingRecompute();
        runGeneration += 1;
        const gen = runGeneration;
        const secret = syncActiveSecret();
        if (!labShowsSecret(secret)) {
          applyLabPending();
        }
        const sliderSamples = sampleAuditSliderValues(AUDIT_RUNS_COUNT);

        activeAuditGeneration = gen;
        syncAuditButton();

        (async () => {
          try {
            await nextPaint();
            if (gen !== runGeneration) {
              return;
            }
            const results = [];
            for (let i = 0; i < AUDIT_RUNS_COUNT; i += 1) {
              if (i > 0) {
                await nextPaint();
                if (gen !== runGeneration) {
                  return;
                }
              }
              const seed = String(sliderSamples[i]);
              const item = await computeTuple(secret, seed);
              if (gen !== runGeneration) {
                return;
              }
              if (!item.ok) {
                applyLabFailure(item.reason);
                return;
              }
              results.push(item);
            }

            assert(
              results.length === AUDIT_RUNS_COUNT,
              "audit must produce exact number of runs",
            );
            const uniqueB = new Set();
            let allIdenticalC = true;
            let allVerified = true;
            const expectedC = results[0].hexC;
            const fragment = document.createDocumentFragment();
            const nextTrail = [];
            const auditEntries = [];

            for (let i = 0; i < results.length; i += 1) {
              const item = results[i];
              const seed = sliderSamples[i];
              uniqueB.add(item.hexB);
              nextTrail.push(item.hexB);
              if (item.hexC !== expectedC) {
                allIdenticalC = false;
              }
              if (!item.matches) {
                allVerified = false;
              }
              auditEntries.push(Object.freeze({ seed, result: item }));
              const li = document.createElement("li");
              const rowBtn = document.createElement("button");
              rowBtn.type = "button";
              rowBtn.className = "audit-row-btn";
              rowBtn.dataset.auditIndex = String(i);
              rowBtn.dataset.rSeed = String(seed);
              rowBtn.setAttribute("aria-pressed", "false");
              const sR = document.createElement("span");
              sR.className = "audit-r";
              sR.textContent = `r#${i + 1}`;
              const sB = document.createElement("span");
              sB.className = "audit-b";
              sB.textContent = `B_: ${item.hexB.slice(0, 26)}…`;
              const sC = document.createElement("span");
              sC.className = "audit-c";
              sC.textContent = `C: ${item.hexC.slice(0, 26)}…`;
              const sActive = document.createElement("span");
              sActive.className = "audit-active-badge";
              sActive.setAttribute("aria-hidden", "true");
              sActive.textContent = "Active";
              rowBtn.append(sR, sB, sC, sActive);
              li.appendChild(rowBtn);
              fragment.appendChild(li);
            }

            const auditPassed = uniqueB.size === AUDIT_RUNS_COUNT
              && allIdenticalC
              && allVerified;
            const lastIndex = results.length - 1;
            auditSnapshot = {
              passed: auditPassed,
              entries: auditEntries,
              activeIndex: lastIndex,
              isStale: false,
            };
            auditRows.textContent = "";
            auditRows.appendChild(fragment);
            syncAuditRowSelection(lastIndex);
            syncAuditStatusDisplay();
            auditLog.hidden = false;

            trailB.length = 0;
            for (let i = 0; i < nextTrail.length; i += 1) {
              trailB.push(nextTrail[i]);
            }
            const lastSliderValue = sliderSamples[sliderSamples.length - 1];
            assert(
              lastSliderValue >= R_SLIDER_MIN && lastSliderValue <= R_SLIDER_MAX,
              "audit slider value out of bounds",
            );
            rSlider.value = String(lastSliderValue);
            const last = results[results.length - 1];
            const flipped = prevBHex ? bitDiff(prevBHex, last.hexB) : 0;
            prevBHex = last.hexB;
            applyLabResult(last, flipped);
          } catch {
            if (gen === runGeneration) {
              applyLabFailure("Unexpected audit computation error");
            }
          } finally {
            if (activeAuditGeneration === gen) {
              activeAuditGeneration = null;
              syncAuditButton();
            }
          }
        })();
      });
    }

    applyLabPending();

    let booted = false;
    function bootLabOnce() {
      if (booted) {
        return;
      }
      booted = true;
      runRecompute();
    }

    if (labSection instanceof HTMLElement && typeof IntersectionObserver === "function") {
      const obs = new IntersectionObserver(
        (entries) => {
          if (entries[0] && entries[0].isIntersecting) {
            obs.disconnect();
            bootLabOnce();
          }
        },
        { rootMargin: "350px 0px" },
      );
      obs.observe(labSection);
    } else {
      bootLabOnce();
    }

    return { redraw: drawLabCanvas };
  }

  function initVaultCutaway(reducedMotionQuery, compactLayoutQuery) {
    const canvas = document.getElementById("vault-canvas");
    const codeEl = document.getElementById("vault-layer-code");
    const badgeEl = document.getElementById("vault-layer-badge");
    const pills = document.querySelectorAll(".vault-pill");
    const strata = document.querySelectorAll(".stratum");
    const strataList = document.getElementById("strata-list");

    if (!(canvas instanceof HTMLCanvasElement) || pills.length !== VAULT_COUNT) {
      return { redraw: () => {} };
    }
    const ctx = canvas.getContext("2d");
    if (ctx === null) {
      return { redraw: () => {} };
    }

    let active = 0;
    let displayIndex = 0;
    let animRaf = 0;
    let scrollLocked = false;
    let scrollLockTimer = 0;
    let strataObserver = null;

    function drawIsoSlab(cx, cy, w, d, h, isActive, pal, meta, idx) {
      ctx.save();
      ctx.translate(cx, cy);

      const topPts = [
        { x: 0, y: -d },
        { x: w, y: 0 },
        { x: 0, y: d },
        { x: -w, y: 0 },
      ];

      ctx.beginPath();
      ctx.moveTo(topPts[3].x, topPts[3].y);
      ctx.lineTo(topPts[2].x, topPts[2].y);
      ctx.lineTo(topPts[2].x, topPts[2].y + h);
      ctx.lineTo(topPts[3].x, topPts[3].y + h);
      ctx.closePath();
      ctx.fillStyle = isActive ? pal.code : pal.elev;
      ctx.fill();
      ctx.strokeStyle = isActive ? pal.brass : pal.lineStrong;
      ctx.lineWidth = isActive ? 1.5 : 1;
      ctx.stroke();

      ctx.beginPath();
      ctx.moveTo(topPts[2].x, topPts[2].y);
      ctx.lineTo(topPts[1].x, topPts[1].y);
      ctx.lineTo(topPts[1].x, topPts[1].y + h);
      ctx.lineTo(topPts[2].x, topPts[2].y + h);
      ctx.closePath();
      ctx.fillStyle = pal.bg;
      ctx.fill();
      ctx.strokeStyle = isActive ? pal.brass : pal.line;
      ctx.stroke();

      ctx.beginPath();
      ctx.moveTo(topPts[0].x, topPts[0].y);
      ctx.lineTo(topPts[1].x, topPts[1].y);
      ctx.lineTo(topPts[2].x, topPts[2].y);
      ctx.lineTo(topPts[3].x, topPts[3].y);
      ctx.closePath();
      ctx.fillStyle = isActive ? pal.plate : pal.elev;
      ctx.fill();
      ctx.strokeStyle = isActive ? pal.brassBright : pal.lineStrong;
      ctx.lineWidth = isActive ? 2 : 1.1;
      ctx.stroke();

      if (isActive) {
        const grad = ctx.createRadialGradient(0, 0, 8, 0, 0, w * 0.85);
        grad.addColorStop(0, idx % 2 === 0 ? pal.brassGlow : pal.mintGlow);
        grad.addColorStop(1, "rgba(0,0,0,0)");
        ctx.fillStyle = grad;
        ctx.fill();
      }

      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillStyle = isActive ? pal.brassBright : pal.ink3;
      ctx.font = '600 10.5px "Geist Mono", monospace';
      ctx.fillText(`0${idx + 1}`, 0, isActive ? -25 : -14);

      ctx.fillStyle = isActive ? pal.ink : pal.ink2;
      ctx.font = '600 13px "Geist Mono", monospace';
      ctx.fillText(meta.short, 0, isActive ? -4 : 6);

      if (isActive) {
        ctx.fillStyle = pal.mint;
        ctx.font = '500 10.5px "Geist Mono", monospace';
        ctx.fillText(meta.sub, 0, 19);
      }

      ctx.restore();
    }

    function draw() {
      const pal = getPalette();
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const W = 680;
      const H = 560;
      const targetW = Math.round(W * dpr);
      const targetH = Math.round(H * dpr);
      if (canvas.width !== targetW || canvas.height !== targetH) {
        canvas.width = targetW;
        canvas.height = targetH;
      }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      ctx.fillStyle = pal.bg;
      ctx.fillRect(0, 0, W, H);

      ctx.fillStyle = pal.line;
      for (let gx = 20; gx < W; gx += 28) {
        for (let gy = 20; gy < H; gy += 28) {
          ctx.fillRect(gx, gy, 1.3, 1.3);
        }
      }

      ctx.strokeStyle = pal.line;
      ctx.lineWidth = 1;
      ctx.setLineDash([4, 6]);
      ctx.beginPath();
      ctx.moveTo(W * 0.5, 42);
      ctx.lineTo(W * 0.5, H - 42);
      ctx.stroke();
      ctx.setLineDash([]);

      for (let idx = VAULT_COUNT - 1; idx >= 0; idx -= 1) {
        const baseY = 114 + idx * 104;
        const dist = idx - displayIndex;
        const spread = Math.abs(dist) < 0.5 ? -8 : dist > 0 ? 18 : -16;
        const isActive = idx === active;
        drawIsoSlab(
          W * 0.5,
          baseY + spread,
          isActive ? 270 : 228,
          isActive ? 74 : 56,
          isActive ? 18 : 13,
          isActive,
          pal,
          VAULT_META[idx],
          idx,
        );
      }
    }

    function animateToActive() {
      animRaf = 0;
      if (reducedMotionQuery.matches) {
        displayIndex = active;
        draw();
        return;
      }
      const diff = active - displayIndex;
      if (Math.abs(diff) < 0.008) {
        displayIndex = active;
        draw();
        return;
      }
      displayIndex += diff * 0.18;
      draw();
      animRaf = window.requestAnimationFrame(animateToActive);
    }

    function setActive(index) {
      assert(Number.isInteger(index), "vault stratum index must be an integer");
      const next = clamp(index, 0, VAULT_COUNT - 1);
      if (next === active && codeEl && codeEl.textContent === VAULT_META[next].code) {
        return;
      }
      active = next;
      const meta = VAULT_META[next];
      if (codeEl) {
        codeEl.textContent = meta.code;
      }
      if (badgeEl) {
        badgeEl.textContent = meta.badge;
      }
      for (let i = 0; i < VAULT_COUNT; i += 1) {
        const on = i === next;
        pills[i].classList.toggle("is-active", on);
        pills[i].setAttribute("aria-pressed", on ? "true" : "false");
        if (strata[i]) {
          strata[i].classList.toggle("is-active", on);
        }
      }
      if (animRaf === 0) {
        animRaf = window.requestAnimationFrame(animateToActive);
      }
    }

    function observeStrata() {
      if (strataObserver === null) {
        return;
      }
      strataObserver.disconnect();
      for (let i = 0; i < strata.length; i += 1) {
        strataObserver.observe(strata[i]);
      }
    }

    function clearScrollLock() {
      scrollLocked = false;
      if (scrollLockTimer !== 0) {
        window.clearTimeout(scrollLockTimer);
        scrollLockTimer = 0;
      }
      window.removeEventListener("scrollend", releaseScrollLock);
    }

    function releaseScrollLock() {
      clearScrollLock();
      observeStrata();
    }

    function lockScrollDuringJump() {
      clearScrollLock();
      scrollLocked = true;
      window.addEventListener("scrollend", releaseScrollLock, { once: true });
      const lockMs = reducedMotionQuery.matches
        ? VAULT_SCROLL_LOCK_REDUCED_MS
        : VAULT_SCROLL_LOCK_MS;
      scrollLockTimer = window.setTimeout(releaseScrollLock, lockMs);
    }

    window.addEventListener("wheel", () => {
      if (scrollLocked) {
        releaseScrollLock();
      }
    }, { passive: true });
    window.addEventListener("touchstart", () => {
      if (scrollLocked) {
        releaseScrollLock();
      }
    }, { passive: true });
    window.addEventListener("keydown", (event) => {
      if (!scrollLocked || !MANUAL_SCROLL_KEYS.includes(event.key)) {
        return;
      }
      if (
        event.key === " "
        && event.target instanceof Element
        && event.target.closest("button, a, input, textarea, select")
      ) {
        return;
      }
      releaseScrollLock();
    }, { passive: true });

    for (let i = 0; i < VAULT_COUNT; i += 1) {
      pills[i].addEventListener("click", () => {
        setActive(i);
        if (compactLayoutQuery.matches || !strata[i]) {
          return;
        }
        lockScrollDuringJump();
        strata[i].scrollIntoView({
          behavior: reducedMotionQuery.matches ? "auto" : "smooth",
          block: "center",
        });
      });
      if (strata[i]) {
        strata[i].addEventListener("click", () => {
          setActive(i);
        });
      }
    }

    if (strataList !== null) {
      strataList.classList.add("is-switchable");
    }

    if (typeof IntersectionObserver === "function") {
      strataObserver = new IntersectionObserver(
        (entries) => {
          if (compactLayoutQuery.matches || scrollLocked) {
            return;
          }
          let next = active;
          for (let i = 0; i < entries.length; i += 1) {
            if (entries[i].isIntersecting) {
              const rawStep = entries[i].target.getAttribute("data-vault-step");
              const step = Number(rawStep);
              if (step === active) {
                return;
              }
              if (Number.isInteger(step) && step >= 0 && step < VAULT_COUNT) {
                next = step;
              }
            }
          }
          setActive(next);
        },
        { rootMargin: "-35% 0px -45% 0px", threshold: 0 },
      );
      observeStrata();
    }

    if (typeof compactLayoutQuery.addEventListener === "function") {
      compactLayoutQuery.addEventListener("change", () => {
        releaseScrollLock();
        draw();
      });
    }

    draw();
    return { redraw: draw };
  }

  function isNutFilter(value) {
    return (
      value === NUT_FILTERS.ALL
      || value === NUT_FILTERS.INFO
      || value === NUT_FILTERS.CORE
    );
  }

  function initNutFilters() {
    const buttons = document.querySelectorAll("[data-nut-filter]");
    const items = document.querySelectorAll("#nut-grid > div");
    assert(buttons.length <= NUT_ITEMS_MAX, "NUT filter button count exceeded cap");
    assert(items.length <= NUT_ITEMS_MAX, "NUT grid item count exceeded cap");
    if (buttons.length === 0 || items.length === 0) {
      return;
    }
    for (let i = 0; i < buttons.length; i += 1) {
      const filter = buttons[i].getAttribute("data-nut-filter");
      assert(isNutFilter(filter), `invalid NUT filter attribute: ${String(filter)}`);
      buttons[i].addEventListener("click", () => {
        for (let b = 0; b < buttons.length; b += 1) {
          const active = buttons[b] === buttons[i];
          buttons[b].classList.toggle("is-active", active);
          buttons[b].setAttribute("aria-pressed", active ? "true" : "false");
        }
        for (let k = 0; k < items.length; k += 1) {
          const cat = items[k].getAttribute("data-nut-cat");
          items[k].hidden = filter !== NUT_FILTERS.ALL && cat !== filter;
        }
      });
    }
  }

  function initSectionObserver() {
    const sectionIds = ["hero", "lifecycle", "blindfold-lab", "architecture", "protocol", "deploy"];
    const sections = [];
    for (let i = 0; i < sectionIds.length; i += 1) {
      const el = document.getElementById(sectionIds[i]);
      if (el instanceof HTMLElement) {
        sections.push(el);
      }
    }
    if (sections.length === 0 || typeof IntersectionObserver !== "function") {
      return;
    }

    const navLinks = document.querySelectorAll("a[data-nav]");
    const railLinks = document.querySelectorAll(".chapter-rail a[data-rail]");
    assert(navLinks.length <= NAV_LINKS_MAX, "nav link count exceeded cap");
    assert(railLinks.length <= NAV_LINKS_MAX, "rail link count exceeded cap");

    function highlight(id) {
      for (let i = 0; i < navLinks.length; i += 1) {
        const current = navLinks[i].getAttribute("data-nav") === id;
        navLinks[i].classList.toggle("is-current", current);
        if (current) {
          navLinks[i].setAttribute("aria-current", "location");
        } else {
          navLinks[i].removeAttribute("aria-current");
        }
      }
      for (let i = 0; i < railLinks.length; i += 1) {
        const current = railLinks[i].getAttribute("data-rail") === id;
        railLinks[i].classList.toggle("is-current", current);
        if (current) {
          railLinks[i].setAttribute("aria-current", "location");
        } else {
          railLinks[i].removeAttribute("aria-current");
        }
      }
    }

    highlight("hero");

    const observer = new IntersectionObserver(
      (entries) => {
        for (let i = 0; i < entries.length; i += 1) {
          if (entries[i].isIntersecting) {
            highlight(entries[i].target.id);
          }
        }
      },
      { rootMargin: "-35% 0px -55% 0px", threshold: 0 },
    );

    for (let i = 0; i < sections.length; i += 1) {
      observer.observe(sections[i]);
    }
  }

  function copyWithTextarea(payload) {
    assert(typeof payload === "string" && payload.length > 0, "copy payload must be non-empty");
    if (typeof document.execCommand !== "function" || !(document.body instanceof HTMLElement)) {
      return false;
    }
    const prev = document.activeElement;
    const area = document.createElement("textarea");
    area.value = payload;
    area.setAttribute("readonly", "");
    area.setAttribute("aria-hidden", "true");
    area.setAttribute("tabindex", "-1");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    let ok = false;
    try {
      area.focus({ preventScroll: true });
      area.select();
      ok = document.execCommand("copy") === true;
    } catch {
      ok = false;
    } finally {
      area.remove();
      if (prev instanceof HTMLElement && prev !== document.body && prev.isConnected) {
        prev.focus({ preventScroll: true });
      }
    }
    return ok;
  }

  async function copyPayload(payload) {
    assert(typeof payload === "string" && payload.length > 0, "copy payload must be non-empty");
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      try {
        await navigator.clipboard.writeText(payload);
        return true;
      } catch {
        return copyWithTextarea(payload);
      }
    }
    return copyWithTextarea(payload);
  }

  function initCopyButtons() {
    const status = document.getElementById("copy-status");
    const buttons = document.querySelectorAll(".copy-btn");
    assert(buttons.length <= COPY_BUTTONS_MAX, "copy button count exceeded cap");
    let statusGeneration = 0;

    function announceStatus(message) {
      statusGeneration += 1;
      const gen = statusGeneration;
      if (status instanceof HTMLElement) {
        status.textContent = message;
      }
      return gen;
    }

    function clearStatusIfCurrent(gen) {
      if (gen === statusGeneration && status instanceof HTMLElement) {
        status.textContent = "";
      }
    }

    for (let i = 0; i < buttons.length; i += 1) {
      const btn = buttons[i];
      assert(btn instanceof HTMLButtonElement, "copy control must be a button");
      const targetId = btn.getAttribute("data-copy");
      assert(targetId !== null && targetId.length > 0, "copy button missing data-copy");
      const source = document.getElementById(targetId);
      assert(source instanceof HTMLElement, `copy target #${targetId} does not exist`);
      const idleLabel = (btn.textContent || "").trim() || COPY_STATES.IDLE.label;
      const subject = (btn.getAttribute("data-copy-subject") || "").trim();
      const copiedAnnouncement = subject.length > 0
        ? `${subject} copied to clipboard.`
        : COPY_STATES.COPIED.announcement;
      const failedAnnouncement = subject.length > 0
        ? `Failed to copy ${subject}.`
        : COPY_STATES.FAILED.announcement;
      btn.hidden = false;
      let timerId = 0;
      let clickGeneration = 0;

      btn.addEventListener("click", () => {
        if (btn.disabled) {
          return;
        }
        clickGeneration += 1;
        const attempt = clickGeneration;
        const text = source.textContent || "";
        assert(text.length > 0, "copy target must not be empty");
        copyPayload(text).then((ok) => {
          if (attempt !== clickGeneration) {
            return;
          }
          if (timerId !== 0) {
            window.clearTimeout(timerId);
            timerId = 0;
          }
          btn.textContent = ok ? COPY_STATES.COPIED.label : COPY_STATES.FAILED.label;
          const announcedGen = announceStatus(ok ? copiedAnnouncement : failedAnnouncement);
          timerId = window.setTimeout(() => {
            timerId = 0;
            btn.textContent = idleLabel;
            clearStatusIfCurrent(announcedGen);
          }, COPY_RESET_MS);
        }).catch(() => {
          if (attempt === clickGeneration) {
            btn.textContent = COPY_STATES.FAILED.label;
            announceStatus(failedAnnouncement);
          }
        });
      });
    }
  }

  function initScrollableTables() {
    const wraps = document.querySelectorAll(".table-wrap");
    assert(wraps.length <= TABLE_WRAPS_MAX, "table wrapper count exceeded cap");
    if (wraps.length === 0) {
      return;
    }

    function syncOne(wrap) {
      assert(wrap instanceof HTMLElement, "table wrapper must be an element");
      const overflowX = window.getComputedStyle(wrap).overflowX;
      const canScroll = (overflowX === "auto" || overflowX === "scroll" || overflowX === "overlay")
        && wrap.scrollWidth > wrap.clientWidth;
      if (canScroll) {
        if (wrap.getAttribute("tabindex") !== "0") {
          wrap.setAttribute("tabindex", "0");
        }
      } else if (wrap.hasAttribute("tabindex")) {
        wrap.removeAttribute("tabindex");
      }
    }

    function syncAll() {
      for (let i = 0; i < wraps.length; i += 1) {
        syncOne(wraps[i]);
      }
    }

    syncAll();
    if (document.readyState !== "complete") {
      window.addEventListener("load", syncAll, { once: true });
    }

    if (typeof ResizeObserver === "function") {
      const observer = new ResizeObserver(syncAll);
      for (let i = 0; i < wraps.length; i += 1) {
        observer.observe(wraps[i]);
        const table = wraps[i].querySelector("table");
        if (table instanceof HTMLElement) {
          observer.observe(table);
        }
      }
    } else {
      window.addEventListener("resize", syncAll, { passive: true });
    }
  }

  function isInsideFixedContainer(element) {
    let node = element;
    while (node instanceof HTMLElement && node !== document.documentElement) {
      if (window.getComputedStyle(node).position === "fixed") {
        return true;
      }
      node = node.parentElement;
    }
    return false;
  }

  function initFocusVisibilityGuard() {
    const header = document.getElementById("site-header");
    let pointerDriven = false;
    let windowRestoreTarget = null;

    document.addEventListener("pointerdown", () => {
      pointerDriven = true;
    }, { capture: true, passive: true });
    document.addEventListener("keydown", () => {
      pointerDriven = false;
    }, { capture: true, passive: true });
    window.addEventListener("blur", () => {
      windowRestoreTarget = document.activeElement;
    });

    document.addEventListener("focusin", (event) => {
      const target = event.target;
      const restoredByWindow = target === windowRestoreTarget;
      windowRestoreTarget = null;
      if (pointerDriven || restoredByWindow) {
        return;
      }
      if (!(target instanceof HTMLElement)) {
        return;
      }
      if (target.classList.contains("skip-link")) {
        return;
      }
      if (header instanceof HTMLElement && header.contains(target)) {
        return;
      }
      if (isInsideFixedContainer(target)) {
        return;
      }
      const rect = target.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) {
        return;
      }
      const headerBottom = header instanceof HTMLElement
        ? Math.max(0, header.getBoundingClientRect().bottom)
        : 0;
      const topBound = headerBottom + FOCUS_CLEARANCE_PX;
      let nextTop = window.scrollY;
      if (rect.top < topBound) {
        nextTop = Math.max(0, window.scrollY + (rect.top - topBound));
      } else if (rect.bottom > window.innerHeight) {
        const maxScrollDown = rect.top - topBound;
        const neededScrollDown = rect.bottom - window.innerHeight + FOCUS_CLEARANCE_PX;
        const delta = Math.min(maxScrollDown, neededScrollDown);
        if (delta > 0) {
          nextTop = window.scrollY + delta;
        }
      }
      if (nextTop !== window.scrollY) {
        window.scrollTo({ top: nextTop, behavior: "instant" });
      }
    });
  }

  function initHeaderHeightSync(root) {
    assert(root instanceof HTMLElement, "document root must be an element");
    const headerInner = document.querySelector("#site-header .header-inner");
    if (!(headerInner instanceof HTMLElement)) {
      return;
    }

    function syncHeaderHeight() {
      const height = headerInner.getBoundingClientRect().height;
      if (height > 0) {
        root.style.setProperty("--header-h", `${Math.ceil(height)}px`);
      }
    }

    syncHeaderHeight();
    if (document.readyState !== "complete") {
      window.addEventListener("load", syncHeaderHeight, { once: true });
    }
    if (
      document.fonts &&
      document.fonts.ready &&
      typeof document.fonts.ready.then === "function"
    ) {
      document.fonts.ready.then(syncHeaderHeight).catch(() => {});
    }

    if (typeof ResizeObserver === "function") {
      const observer = new ResizeObserver(syncHeaderHeight);
      observer.observe(headerInner);
    } else {
      window.addEventListener("resize", syncHeaderHeight, { passive: true });
    }
  }

  function boot() {
    const root = document.documentElement;
    const reducedMotionQuery = typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-reduced-motion: reduce)")
      : Object.freeze({ matches: false });
    const compactLayoutQuery = typeof window.matchMedia === "function"
      ? window.matchMedia(COMPACT_LAYOUT_QUERY)
      : Object.freeze({ matches: false });

    const heroMedallion = initHeroMedallion(reducedMotionQuery);
    const choreography = initScrollChoreography(
      reducedMotionQuery,
      compactLayoutQuery,
      heroMedallion,
    );
    const lab = initBlindfoldLab();
    const vault = initVaultCutaway(reducedMotionQuery, compactLayoutQuery);

    function redrawAllCanvases() {
      heroMedallion.redraw();
      choreography.redraw();
      lab.redraw();
      vault.redraw();
    }

    initTheme(root, redrawAllCanvases);
    initMobileMenu();
    initHeaderHeightSync(root);
    initNutFilters();
    initSectionObserver();
    initCopyButtons();
    initScrollableTables();
    initFocusVisibilityGuard();

    if (document.readyState !== "complete") {
      window.addEventListener(
        "load",
        () => {
          invalidatePaletteCache();
          redrawAllCanvases();
        },
        { once: true },
      );
    }

    if (document.fonts && document.fonts.ready && typeof document.fonts.ready.then === "function") {
      document.fonts.ready.then(redrawAllCanvases).catch(() => {});
    }
  }

  assertConfig();
  applyInitialTheme(document.documentElement);

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot, { once: true });
  } else {
    boot();
  }
})();
