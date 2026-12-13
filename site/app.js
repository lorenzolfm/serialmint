(() => {
  const root = document.documentElement;
  const storageKey = "serialmint-theme";
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  const toggle = document.getElementById("theme-toggle");

  function resolvedTheme() {
    const saved = root.getAttribute("data-theme");
    if (saved === "dark" || saved === "light") {
      return saved;
    }
    return media.matches ? "dark" : "light";
  }

  function syncToggle() {
    if (!toggle) {
      return;
    }
    const current = resolvedTheme();
    const next = current === "dark" ? "light" : "dark";
    toggle.textContent = current === "dark" ? "Light" : "Dark";
    toggle.setAttribute("aria-label", `Switch to ${next} theme`);
  }

  try {
    const stored = window.localStorage.getItem(storageKey);
    if (stored === "dark" || stored === "light") {
      root.setAttribute("data-theme", stored);
    }
  } catch {
  }

  if (toggle) {
    toggle.hidden = false;
    syncToggle();
    toggle.addEventListener("click", () => {
      const next = resolvedTheme() === "dark" ? "light" : "dark";
      root.setAttribute("data-theme", next);
      try {
        window.localStorage.setItem(storageKey, next);
      } catch {
      }
      syncToggle();
    });
    media.addEventListener("change", syncToggle);
  }

  const status = document.getElementById("copy-status");
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    for (const button of document.querySelectorAll(".copy-btn")) {
      button.hidden = false;
      button.addEventListener("click", async () => {
        const targetId = button.getAttribute("data-copy");
        const source = targetId ? document.getElementById(targetId) : null;
        if (!source) {
          return;
        }
        try {
          await navigator.clipboard.writeText(source.textContent || "");
          button.textContent = "Copied";
          if (status) {
            status.textContent = "Command copied to clipboard.";
          }
          window.setTimeout(() => {
            button.textContent = "Copy";
          }, 1800);
        } catch {
          button.textContent = "Failed";
        }
      });
    }
  }
})();
