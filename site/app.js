const REVEAL_MARGIN = "0px 0px -22% 0px";
const MOTION_PAUSED = "paused";
const MOTION_LABEL = Object.freeze({
  paused: "Play motion",
  playing: "Pause motion",
});
const still = matchMedia("(prefers-reduced-motion: reduce)");

function isPaused() {
  return still.matches || document.documentElement.dataset.motion === MOTION_PAUSED;
}

function motionControl() {
  const root = document.documentElement;
  const toggle = document.getElementById("coin-toggle");
  let label = null;
  if (toggle !== null) {
    if (!(toggle instanceof HTMLButtonElement)) {
      throw new TypeError("coin-toggle must be a button element");
    }
    label = toggle.querySelector(".motion-label");
    if (!(label instanceof Element)) {
      throw new TypeError("coin-toggle must contain a .motion-label element");
    }
  }

  let userPaused = false;
  const isQuiet = () => still.matches || userPaused;
  let wasQuiet = isQuiet();

  const syncRoot = (quiet) => {
    if (typeof quiet !== "boolean") {
      throw new TypeError("motion quiet state must be a boolean");
    }
    if (quiet) root.dataset.motion = MOTION_PAUSED;
    else delete root.dataset.motion;
    if ((root.dataset.motion === MOTION_PAUSED) !== quiet) {
      throw new Error("root motion attribute out of sync");
    }
  };

  const syncToggle = () => {
    if (toggle === null) return;
    const expectedLabel = userPaused ? MOTION_LABEL.paused : MOTION_LABEL.playing;
    toggle.hidden = still.matches;
    label.textContent = expectedLabel;
    if (toggle.hidden !== still.matches) {
      throw new Error("motion toggle visibility out of sync");
    }
    if (label.textContent !== expectedLabel) {
      throw new Error("motion toggle label out of sync");
    }
  };

  const syncMotion = () => {
    const nowQuiet = isQuiet();
    syncRoot(nowQuiet);
    syncToggle();
    if (nowQuiet === wasQuiet) return;
    wasQuiet = nowQuiet;
    root.dispatchEvent(
      new CustomEvent("motionchange", {
        bubbles: true,
        detail: { paused: nowQuiet },
      }),
    );
  };

  syncRoot(wasQuiet);
  syncToggle();

  if (toggle !== null) {
    toggle.addEventListener("click", () => {
      if (still.matches) return;
      userPaused = !userPaused;
      syncMotion();
    });
  }
  if (typeof still.addEventListener === "function") {
    still.addEventListener("change", syncMotion);
  }
}

function arm(selector, { rootMargin = REVEAL_MARGIN, onToggle = false } = {}) {
  if (typeof selector !== "string" || selector.length === 0) {
    throw new TypeError("arm selector must be a non-empty string");
  }
  if (typeof rootMargin !== "string" || rootMargin.length === 0) {
    throw new TypeError("arm rootMargin must be a non-empty string");
  }
  if (typeof onToggle !== "boolean") {
    throw new TypeError("arm onToggle must be a boolean");
  }
  if (isPaused() || typeof IntersectionObserver !== "function") return;
  for (const element of document.querySelectorAll(selector)) {
    if (element.classList.contains("armed") || element.classList.contains("seen")) continue;

    let revealed = false;
    const onMotionChange = () => {
      if (isPaused()) reveal();
    };
    const watch = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) reveal();
      },
      { root: null, rootMargin, threshold: 0 },
    );
    const cleanup = () => {
      watch.disconnect();
      if (onToggle) {
        element.removeEventListener("toggle", reveal, true);
      }
      document.documentElement.removeEventListener("motionchange", onMotionChange);
      if (typeof still.removeEventListener === "function") {
        still.removeEventListener("change", onMotionChange);
      }
    };
    const reveal = () => {
      if (revealed) return;
      revealed = true;
      cleanup();
      element.classList.add("seen");
    };

    try {
      watch.observe(element);
      if (onToggle) {
        element.addEventListener("toggle", reveal, { capture: true, once: true });
      }
      document.documentElement.addEventListener("motionchange", onMotionChange);
      if (typeof still.addEventListener === "function") {
        still.addEventListener("change", onMotionChange);
      }
    } catch (error) {
      cleanup();
      throw error;
    }
    element.classList.add("armed");
  }
}

const COPY_RESET_MS = 2000;
const STATUS_ANNOUNCE_MS = 50;
if (!Number.isFinite(STATUS_ANNOUNCE_MS) || STATUS_ANNOUNCE_MS <= 0) {
  throw new RangeError("STATUS_ANNOUNCE_MS must be a positive finite number");
}
if (!Number.isFinite(COPY_RESET_MS) || COPY_RESET_MS <= STATUS_ANNOUNCE_MS) {
  throw new RangeError("COPY_RESET_MS must exceed STATUS_ANNOUNCE_MS");
}
const COPY_IDLE_LABEL = "Copy";
const COPY_OUTCOME = Object.freeze({
  copied: Object.freeze({
    label: "Copied",
    status: "Copied install commands.",
    visible: false,
  }),
  failed: Object.freeze({
    label: "Copy failed",
    status: "Could not copy. Select the commands by hand.",
    visible: true,
  }),
});

function isStatusRegion(element) {
  return (
    element instanceof Element &&
    element.getAttribute("role") === "status" &&
    element.getAttribute("aria-atomic") === "true"
  );
}

function createStatusAnnouncer(element) {
  if (!isStatusRegion(element)) {
    throw new TypeError("status announcer requires an atomic status element");
  }
  const initial = element.textContent;
  let state =
    initial.trim().length > 0 ? { kind: "announced", message: initial } : { kind: "idle" };
  let sequence = 0;

  const cancelPending = () => {
    sequence += 1;
    if (state.kind === "pending") {
      clearTimeout(state.timer);
    }
  };

  const clear = () => {
    cancelPending();
    element.textContent = "";
    if (state.kind !== "idle") {
      state = { kind: "cleared", message: state.message };
    }
  };

  const reset = () => {
    cancelPending();
    element.textContent = "";
    state = { kind: "idle" };
  };

  const announce = (message) => {
    if (typeof message !== "string" || message.trim().length === 0) {
      throw new TypeError("status message must be a non-empty string");
    }
    if (state.kind !== "idle" && state.message === message) {
      clear();
      const current = sequence;
      const timer = setTimeout(() => {
        if (current !== sequence) return;
        if (state.kind !== "pending" || state.timer !== timer) {
          throw new Error("status announcer timer fired outside pending state");
        }
        element.textContent = message;
        state = { kind: "announced", message };
      }, STATUS_ANNOUNCE_MS);
      state = { kind: "pending", message, timer };
      return;
    }
    cancelPending();
    element.textContent = message;
    state = { kind: "announced", message };
  };

  return Object.freeze({ clear, announce, reset });
}

function copying() {
  if (typeof navigator.clipboard?.writeText !== "function") return;
  for (const button of document.querySelectorAll("[data-copy]")) {
    const source = document.getElementById(button.dataset.copy ?? "");
    const status = document.getElementById(button.dataset.status ?? "");
    if (!source || !isStatusRegion(status)) continue;
    const text = source.textContent.trim();
    if (!text) continue;

    const announcer = createStatusAnnouncer(status);
    let attempt = 0;
    let resetTimer;

    const clearReset = () => {
      clearTimeout(resetTimer);
      resetTimer = undefined;
    };

    button.hidden = false;
    button.addEventListener("click", async () => {
      const current = ++attempt;
      clearReset();
      button.textContent = COPY_IDLE_LABEL;
      status.classList.add("hush");
      announcer.clear();

      let next = COPY_OUTCOME.copied;
      try {
        await navigator.clipboard.writeText(text);
      } catch {
        next = COPY_OUTCOME.failed;
      }
      if (current !== attempt) return;

      button.textContent = next.label;
      status.classList.toggle("hush", !next.visible);
      announcer.announce(next.status);

      resetTimer = setTimeout(() => {
        if (current !== attempt) return;
        resetTimer = undefined;
        button.textContent = COPY_IDLE_LABEL;
        status.classList.add("hush");
        announcer.reset();
      }, COPY_RESET_MS);
    });
  }
}

function spending() {
  const till = document.getElementById("till");
  const button = document.getElementById("spend");
  const outcome = document.getElementById("outcome");
  const replies = [...(till?.querySelectorAll(".reply") ?? [])];
  if (!till || !button || !isStatusRegion(outcome) || replies.length !== 2) return;

  const announcer = createStatusAnnouncer(outcome);
  const [accepted, refused] = replies.map((reply) => reply.textContent);
  let winner = null;
  let pay = null;

  const settle = () => {
    if (winner !== 0 && winner !== 1) {
      throw new RangeError(`invalid till winner: ${winner}`);
    }
    replies.forEach((reply, side) => {
      const won = side === winner;
      reply.textContent = won ? accepted : refused;
      reply.classList.toggle("lost", !won);
    });
    till.classList.remove("open");
    const [first, second] = winner === 0 ? ["A", "B"] : ["B", "A"];
    announcer.announce(`Wallet ${first} was paid. Wallet ${second} was refused.`);
  };
  const race = (toss) => {
    announcer.clear();
    winner = Math.random() < 0.5 ? 0 : 1;
    if (!pay) {
      settle();
      return;
    }
    till.classList.add("open");
    pay(winner, { toss, onLand: settle });
  };

  button.hidden = false;
  button.addEventListener("click", () => {
    if (till.classList.contains("open")) return;
    race(true);
  });

  till.addEventListener("ready", ({ detail }) => {
    if (typeof detail !== "function") return;
    pay = detail;
  });

  till.addEventListener("unready", () => {
    pay = null;
    if (till.classList.contains("open")) {
      if (winner !== null) settle();
      else till.classList.remove("open");
    }
  });

  till.addEventListener("arrive", () => {
    if (!pay || till.classList.contains("open")) return;
    if (winner !== null) {
      pay(winner);
      return;
    }
    race(false);
  });
}

function overflowing() {
  const commands = document.getElementById("commands");
  if (!commands) return;

  const update = () => {
    const maxScroll = commands.scrollWidth - commands.clientWidth;
    const left = commands.scrollLeft > 1;
    const right = maxScroll > 1 && commands.scrollLeft < maxScroll - 1;
    commands.toggleAttribute("data-overflow-left", left);
    commands.toggleAttribute("data-overflow-right", right);
  };

  commands.addEventListener("scroll", update, { passive: true });
  if (typeof ResizeObserver === "function") {
    new ResizeObserver(update).observe(commands);
  }
  window.addEventListener("resize", update, { passive: true });
  document.fonts?.ready.then(update);
  update();
}

for (const start of [
  motionControl,
  () => arm(".only, .poster h3", { rootMargin: REVEAL_MARGIN, onToggle: false }),
  () => arm(".asks", { rootMargin: "0px", onToggle: true }),
  copying,
  overflowing,
  spending,
]) {
  try {
    start();
  } catch (error) {
    console.error(error);
  }
}
