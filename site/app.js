(() => {
  const THEMES = Object.freeze({
    DARK: "dark",
    LIGHT: "light",
  });
  const THEME_STORAGE_KEY = "serialmint-theme";
  const COPY_RESET_DELAY_MS = 1800;
  const COPY_BUTTONS_MAX = 32;
  const TABLE_WRAPS_MAX = 16;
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

  function syncThemeToggle(themeToggle, root, darkSchemeQuery) {
    assert(themeToggle instanceof HTMLButtonElement, "theme toggle must be a button");
    const current = resolveTheme(root, darkSchemeQuery);
    const next = oppositeTheme(current);
    themeToggle.textContent = next === THEMES.LIGHT ? "Light" : "Dark";
    themeToggle.setAttribute("aria-label", `Switch to ${next} theme`);
  }

  function initThemeToggle(root) {
    assert(root instanceof HTMLElement, "document root must be an element");
    const darkSchemeQuery = window.matchMedia("(prefers-color-scheme: dark)");
    const stored = readStoredTheme();
    if (stored !== null) {
      root.setAttribute("data-theme", stored);
    }

    const themeToggle = document.getElementById("theme-toggle");
    if (!(themeToggle instanceof HTMLButtonElement)) {
      return;
    }

    themeToggle.hidden = false;
    syncThemeToggle(themeToggle, root, darkSchemeQuery);
    themeToggle.addEventListener("click", () => {
      const next = oppositeTheme(resolveTheme(root, darkSchemeQuery));
      root.setAttribute("data-theme", next);
      writeStoredTheme(next);
      syncThemeToggle(themeToggle, root, darkSchemeQuery);
    });
    darkSchemeQuery.addEventListener("change", () => {
      syncThemeToggle(themeToggle, root, darkSchemeQuery);
    });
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

  function initCopyButtons() {
    assert(Number.isInteger(COPY_RESET_DELAY_MS), "copy reset delay must be an integer");
    assert(COPY_RESET_DELAY_MS > 0, "copy reset delay must be positive");
    if (!navigator.clipboard || typeof navigator.clipboard.writeText !== "function") {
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

        let outcome = COPY_STATES.FAILED;
        try {
          await navigator.clipboard.writeText(payload);
          outcome = COPY_STATES.COPIED;
        } catch {
          outcome = COPY_STATES.FAILED;
        }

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

  function syncScrollableTable(wrap) {
    assert(wrap instanceof HTMLElement, "table wrapper must be an element");
    const overflowX = window.getComputedStyle(wrap).overflowX;
    const isScrollable = overflowX !== "visible" && wrap.scrollWidth > wrap.clientWidth;
    if (isScrollable) {
      wrap.setAttribute("tabindex", "0");
    } else {
      wrap.removeAttribute("tabindex");
    }
  }

  function initScrollableTables() {
    const tableWraps = document.querySelectorAll(".table-wrap");
    assert(
      tableWraps.length <= TABLE_WRAPS_MAX,
      `table wrapper count ${tableWraps.length} exceeds ${TABLE_WRAPS_MAX}`,
    );
    if (tableWraps.length === 0) {
      return;
    }

    function syncAll() {
      for (let index = 0; index < tableWraps.length; index += 1) {
        syncScrollableTable(tableWraps[index]);
      }
    }

    syncAll();

    if (typeof ResizeObserver === "function") {
      const observer = new ResizeObserver(syncAll);
      for (let index = 0; index < tableWraps.length; index += 1) {
        const wrap = tableWraps[index];
        observer.observe(wrap);
        if (wrap.firstElementChild instanceof HTMLElement) {
          observer.observe(wrap.firstElementChild);
        }
      }
    } else {
      window.addEventListener("resize", syncAll);
    }
  }

  initThemeToggle(document.documentElement);
  initCopyButtons();
  initScrollableTables();
})();
