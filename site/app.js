(() => {
  const THEMES = Object.freeze({
    DARK: "dark",
    LIGHT: "light",
  });
  const THEME_META = Object.freeze({
    [THEMES.DARK]: Object.freeze({ color: "#0d1113", switchLabel: "Use dark" }),
    [THEMES.LIGHT]: Object.freeze({ color: "#f8f6f1", switchLabel: "Use light" }),
  });
  const THEME_STORAGE_KEY = "serialmint-theme";
  const THEME_COLOR_METAS_MAX = 4;
  const COPY_RESET_DELAY_MS = 1800;
  const COPY_BUTTONS_MAX = 32;
  const TABLE_WRAPS_MAX = 16;
  const SCROLLABLE_OVERFLOW_X = Object.freeze({
    AUTO: "auto",
    SCROLL: "scroll",
    OVERLAY: "overlay",
  });
  const COPY_STATES = Object.freeze({
    IDLE: Object.freeze({ label: "Copy", announcement: "" }),
    COPIED: Object.freeze({ label: "Copied", announcement: "Command copied to clipboard." }),
    FAILED: Object.freeze({ label: "Failed", announcement: "Failed to copy command." }),
  });

  function assert(condition, message) {
    if (!condition) {
      throw new Error(`serialmint site invariant violated: ${message}`);
    }
  }

  function assertThemeConfig() {
    const themeValues = Object.values(THEMES);
    assert(themeValues.length === 2, "expected exactly two themes");
    for (let index = 0; index < themeValues.length; index += 1) {
      const theme = themeValues[index];
      const meta = THEME_META[theme];
      assert(meta !== undefined, `missing theme metadata for ${theme}`);
      assert(typeof meta.color === "string", `theme color must be a string for ${theme}`);
      assert(meta.color.length > 0, `theme color must not be empty for ${theme}`);
      assert(
        typeof meta.switchLabel === "string",
        `theme switch label must be a string for ${theme}`,
      );
      assert(meta.switchLabel.length > 0, `theme switch label must not be empty for ${theme}`);
    }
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
    assert(isTheme(next), "opposite theme must be valid");
    assert(next !== theme, "opposite theme must differ");
    return next;
  }

  function createDarkSchemeQuery() {
    if (typeof window.matchMedia === "function") {
      const query = window.matchMedia("(prefers-color-scheme: dark)");
      assert(typeof query.matches === "boolean", "media query must expose matches");
      return query;
    }
    return Object.freeze({ matches: false });
  }

  function readStoredTheme() {
    try {
      const stored = parseTheme(window.localStorage.getItem(THEME_STORAGE_KEY));
      assert(stored === null || isTheme(stored), "parsed stored theme must be valid or null");
      return stored;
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

  function resolveTheme(root, darkSchemeQuery) {
    assert(root instanceof HTMLElement, "root element must exist");
    assert(typeof darkSchemeQuery.matches === "boolean", "media query must expose matches");
    const explicit = parseTheme(root.getAttribute("data-theme"));
    const resolved = explicit !== null
      ? explicit
      : (darkSchemeQuery.matches ? THEMES.DARK : THEMES.LIGHT);
    assert(isTheme(resolved), "resolved theme must be valid");
    return resolved;
  }

  function syncThemeColor(theme) {
    assert(isTheme(theme), `cannot sync theme color for invalid theme ${String(theme)}`);
    const color = THEME_META[theme].color;
    const metas = document.querySelectorAll('meta[name="theme-color"]');
    assert(
      metas.length <= THEME_COLOR_METAS_MAX,
      `theme-color meta count ${metas.length} exceeds ${THEME_COLOR_METAS_MAX}`,
    );
    for (let index = 0; index < metas.length; index += 1) {
      const meta = metas[index];
      assert(meta instanceof HTMLMetaElement, "theme-color node must be a meta element");
      meta.setAttribute("content", color);
    }
  }

  function applyInitialTheme(root, darkSchemeQuery) {
    assert(root instanceof HTMLElement, "document root must be an element");
    assert(typeof darkSchemeQuery.matches === "boolean", "media query must expose matches");
    const stored = readStoredTheme();
    if (stored !== null) {
      root.setAttribute("data-theme", stored);
    }
    syncThemeColor(resolveTheme(root, darkSchemeQuery));
  }

  function syncThemeToggle(themeToggle, root, darkSchemeQuery) {
    assert(themeToggle instanceof HTMLButtonElement, "theme toggle must be a button");
    const current = resolveTheme(root, darkSchemeQuery);
    const next = oppositeTheme(current);
    syncThemeColor(current);
    const nextMeta = THEME_META[next];
    assert(nextMeta !== undefined, `missing theme metadata for ${next}`);
    themeToggle.textContent = nextMeta.switchLabel;
    themeToggle.setAttribute("aria-label", `Switch to ${next} theme`);
  }

  function initThemeToggle(root, darkSchemeQuery) {
    assert(root instanceof HTMLElement, "document root must be an element");
    assert(typeof darkSchemeQuery.matches === "boolean", "media query must expose matches");

    const themeToggle = document.getElementById("theme-toggle");
    if (themeToggle instanceof HTMLButtonElement) {
      themeToggle.hidden = false;
      syncThemeToggle(themeToggle, root, darkSchemeQuery);
      themeToggle.addEventListener("click", () => {
        const next = oppositeTheme(resolveTheme(root, darkSchemeQuery));
        root.setAttribute("data-theme", next);
        writeStoredTheme(next);
        syncThemeToggle(themeToggle, root, darkSchemeQuery);
      });
    } else {
      syncThemeColor(resolveTheme(root, darkSchemeQuery));
    }

    if (typeof darkSchemeQuery.addEventListener === "function") {
      darkSchemeQuery.addEventListener("change", () => {
        if (themeToggle instanceof HTMLButtonElement) {
          syncThemeToggle(themeToggle, root, darkSchemeQuery);
        } else {
          syncThemeColor(resolveTheme(root, darkSchemeQuery));
        }
      });
    }
  }

  function resolveCopySource(button) {
    assert(button instanceof HTMLButtonElement, "copy control must be a button");
    const targetId = button.getAttribute("data-copy");
    assert(targetId !== null, "copy button missing data-copy");
    assert(targetId.length > 0, "copy button has empty data-copy");
    const source = document.getElementById(targetId);
    assert(source instanceof HTMLElement, `copy target #${targetId} does not exist`);
    assert(source.textContent !== null, `copy target #${targetId} has no text`);
    assert(source.textContent.trim().length > 0, `copy target #${targetId} is empty`);
    return source;
  }

  function hasAsyncClipboard() {
    return Boolean(
      navigator.clipboard && typeof navigator.clipboard.writeText === "function",
    );
  }

  function hasExecCommandCopy() {
    return typeof document.execCommand === "function";
  }

  function copyTextWithExecCommand(payload) {
    assert(typeof payload === "string", "copy payload must be a string");
    assert(payload.length > 0, "copy payload must not be empty");
    if (!hasExecCommandCopy()) {
      return false;
    }
    if (!(document.body instanceof HTMLElement)) {
      return false;
    }

    const activeElement = document.activeElement;
    const textarea = document.createElement("textarea");
    textarea.value = payload;
    textarea.setAttribute("readonly", "");
    textarea.setAttribute("aria-hidden", "true");
    textarea.setAttribute("tabindex", "-1");
    textarea.style.position = "fixed";
    textarea.style.top = "0";
    textarea.style.left = "0";
    textarea.style.width = "1px";
    textarea.style.height = "1px";
    textarea.style.padding = "0";
    textarea.style.border = "0";
    textarea.style.opacity = "0";
    textarea.style.pointerEvents = "none";

    let copied = false;

    document.body.appendChild(textarea);
    try {
      textarea.focus({ preventScroll: true });
      textarea.select();
      textarea.setSelectionRange(0, textarea.value.length);
      copied = document.execCommand("copy") === true;
    } catch {
      copied = false;
    } finally {
      textarea.remove();
      if (
        activeElement instanceof HTMLElement
        && activeElement !== document.body
        && activeElement.isConnected
      ) {
        activeElement.focus({ preventScroll: true });
      }
    }

    assert(!textarea.isConnected, "temporary copy textarea must be removed");
    assert(typeof copied === "boolean", "copy outcome must be a boolean");
    return copied;
  }

  async function copyToClipboard(payload) {
    assert(typeof payload === "string", "copy payload must be a string");
    assert(payload.length > 0, "copy payload must not be empty");
    if (hasAsyncClipboard()) {
      try {
        await navigator.clipboard.writeText(payload);
        return true;
      } catch {
        const fallbackCopied = copyTextWithExecCommand(payload);
        assert(typeof fallbackCopied === "boolean", "fallback copy outcome must be a boolean");
        return fallbackCopied;
      }
    }
    const copied = copyTextWithExecCommand(payload);
    assert(typeof copied === "boolean", "copy outcome must be a boolean");
    return copied;
  }

  function initCopyButtons() {
    assert(Number.isInteger(COPY_RESET_DELAY_MS), "copy reset delay must be an integer");
    assert(COPY_RESET_DELAY_MS > 0, "copy reset delay must be positive");
    if (!hasAsyncClipboard() && !hasExecCommandCopy()) {
      return;
    }

    const copyStatus = document.getElementById("copy-status");
    const copyButtons = document.querySelectorAll(".copy-btn");
    assert(
      copyButtons.length <= COPY_BUTTONS_MAX,
      `copy button count ${copyButtons.length} exceeds ${COPY_BUTTONS_MAX}`,
    );

    let statusGeneration = 0;

    function announceStatus(message) {
      assert(typeof message === "string", "copy status message must be a string");
      if (!(copyStatus instanceof HTMLElement)) {
        return 0;
      }
      statusGeneration += 1;
      const generation = statusGeneration;
      copyStatus.textContent = message;
      return generation;
    }

    function clearStatusIfCurrent(generation) {
      if (copyStatus instanceof HTMLElement && generation === statusGeneration) {
        copyStatus.textContent = "";
      }
    }

    for (let index = 0; index < copyButtons.length; index += 1) {
      const button = copyButtons[index];
      const source = resolveCopySource(button);
      let resetTimerId = null;
      let clickGeneration = 0;

      button.hidden = false;
      button.addEventListener("click", async () => {
        clickGeneration += 1;
        const attempt = clickGeneration;
        const payload = source.textContent || "";
        assert(payload.length > 0, "copy payload must not be empty");

        const copied = await copyToClipboard(payload);
        const outcome = copied ? COPY_STATES.COPIED : COPY_STATES.FAILED;

        if (attempt !== clickGeneration) {
          return;
        }

        if (resetTimerId !== null) {
          window.clearTimeout(resetTimerId);
          resetTimerId = null;
        }

        button.textContent = outcome.label;
        const announcedGeneration = announceStatus(outcome.announcement);
        resetTimerId = window.setTimeout(() => {
          resetTimerId = null;
          button.textContent = COPY_STATES.IDLE.label;
          clearStatusIfCurrent(announcedGeneration);
        }, COPY_RESET_DELAY_MS);
      });
    }
  }

  function isScrollableOverflowX(value) {
    assert(typeof value === "string", "computed overflow-x must be a string");
    return (
      value === SCROLLABLE_OVERFLOW_X.AUTO
      || value === SCROLLABLE_OVERFLOW_X.SCROLL
      || value === SCROLLABLE_OVERFLOW_X.OVERLAY
    );
  }

  function resolveTableElement(tableWrap) {
    assert(tableWrap instanceof HTMLElement, "table wrapper must be an element");
    const table = tableWrap.querySelector("table");
    assert(table instanceof HTMLTableElement, "table wrapper must contain a table");
    return table;
  }

  function syncScrollableTable(tableWrap) {
    assert(tableWrap instanceof HTMLElement, "table wrapper must be an element");
    assert(tableWrap.clientWidth >= 0, "table wrapper clientWidth must be non-negative");
    assert(tableWrap.scrollWidth >= 0, "table wrapper scrollWidth must be non-negative");

    const overflowX = window.getComputedStyle(tableWrap).overflowX;
    let isScrollable = false;
    if (isScrollableOverflowX(overflowX)) {
      if (tableWrap.scrollWidth > tableWrap.clientWidth) {
        isScrollable = true;
      }
    }

    if (isScrollable) {
      if (tableWrap.getAttribute("tabindex") !== "0") {
        tableWrap.setAttribute("tabindex", "0");
      }
      assert(
        tableWrap.getAttribute("tabindex") === "0",
        "scrollable table wrapper must have tabindex 0",
      );
    } else {
      if (tableWrap.hasAttribute("tabindex")) {
        tableWrap.removeAttribute("tabindex");
      }
      assert(
        !tableWrap.hasAttribute("tabindex"),
        "non-scrollable table wrapper must not have tabindex",
      );
    }
  }

  function initScrollableTables() {
    assert(Number.isInteger(TABLE_WRAPS_MAX), "table wrapper cap must be an integer");
    assert(TABLE_WRAPS_MAX > 0, "table wrapper cap must be positive");
    const tableWraps = document.querySelectorAll(".table-wrap");
    assert(
      tableWraps.length <= TABLE_WRAPS_MAX,
      `table wrapper count ${tableWraps.length} exceeds ${TABLE_WRAPS_MAX}`,
    );
    if (tableWraps.length === 0) {
      return;
    }

    const tables = [];
    for (let index = 0; index < tableWraps.length; index += 1) {
      tables.push(resolveTableElement(tableWraps[index]));
    }
    assert(tables.length === tableWraps.length, "each table wrapper must resolve one table");

    function syncAllTableWraps() {
      assert(
        tableWraps.length <= TABLE_WRAPS_MAX,
        `table wrapper count ${tableWraps.length} exceeds ${TABLE_WRAPS_MAX}`,
      );
      for (let index = 0; index < tableWraps.length; index += 1) {
        syncScrollableTable(tableWraps[index]);
      }
    }

    syncAllTableWraps();

    if (document.readyState !== "complete") {
      window.addEventListener("load", syncAllTableWraps, { once: true });
    }

    if (typeof ResizeObserver === "function") {
      const observer = new ResizeObserver(syncAllTableWraps);
      for (let index = 0; index < tableWraps.length; index += 1) {
        observer.observe(tableWraps[index]);
        observer.observe(tables[index]);
      }
    } else {
      window.addEventListener("resize", syncAllTableWraps, { passive: true });
    }
  }

  function initPage(root, darkSchemeQuery) {
    assert(root instanceof HTMLElement, "document root must be an element");
    assert(typeof darkSchemeQuery.matches === "boolean", "media query must expose matches");
    initThemeToggle(root, darkSchemeQuery);
    initCopyButtons();
    initScrollableTables();
  }

  assertThemeConfig();
  const root = document.documentElement;
  const darkSchemeQuery = createDarkSchemeQuery();
  applyInitialTheme(root, darkSchemeQuery);

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => {
      initPage(root, darkSchemeQuery);
    }, { once: true });
  } else {
    initPage(root, darkSchemeQuery);
  }
})();
