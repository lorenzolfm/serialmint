const REVEAL_MARGIN = "0px 0px -22% 0px";
const still = matchMedia("(prefers-reduced-motion: reduce)");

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
  if (still.matches || typeof IntersectionObserver !== "function") return;
  for (const element of document.querySelectorAll(selector)) {
    if (element.classList.contains("armed") || element.classList.contains("seen")) continue;

    let revealed = false;
    const onStillChange = () => {
      if (still.matches) reveal();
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
      if (typeof still.removeEventListener === "function") {
        still.removeEventListener("change", onStillChange);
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
      if (typeof still.addEventListener === "function") {
        still.addEventListener("change", onStillChange);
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
const COPY_STATE = Object.freeze({
  idle: Object.freeze({ label: "Copy", status: "" }),
  copied: Object.freeze({ label: "Copied", status: "Copied install commands." }),
  failed: Object.freeze({
    label: "Select it by hand",
    status: "Could not copy. Select the commands by hand.",
  }),
});

function createStatusAnnouncer(element) {
  let lastAnnounced = "";
  let timer;
  let sequence = 0;

  const cancel = () => {
    sequence += 1;
    clearTimeout(timer);
    timer = undefined;
  };

  const clear = () => {
    cancel();
    element.textContent = "";
  };

  const reset = () => {
    clear();
    lastAnnounced = "";
  };

  const announce = (message) => {
    if (!message) {
      reset();
      return;
    }
    if (lastAnnounced === message) {
      clear();
      const current = sequence;
      timer = setTimeout(() => {
        timer = undefined;
        if (current !== sequence) return;
        element.textContent = message;
        lastAnnounced = message;
      }, STATUS_ANNOUNCE_MS);
      return;
    }
    cancel();
    element.textContent = message;
    lastAnnounced = message;
  };

  return { clear, announce, reset };
}

function copying() {
  if (typeof navigator.clipboard?.writeText !== "function") return;
  for (const button of document.querySelectorAll("[data-copy]")) {
    const source = document.getElementById(button.dataset.copy ?? "");
    const status = document.getElementById(button.dataset.status ?? "");
    if (!source || !status || status.getAttribute("role") !== "status") continue;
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
      button.textContent = COPY_STATE.idle.label;
      announcer.clear();

      let next = COPY_STATE.copied;
      try {
        await navigator.clipboard.writeText(text);
      } catch {
        next = COPY_STATE.failed;
      }
      if (current !== attempt) return;

      button.textContent = next.label;
      announcer.announce(next.status);

      resetTimer = setTimeout(() => {
        resetTimer = undefined;
        if (current !== attempt) return;
        button.textContent = COPY_STATE.idle.label;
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
  if (!till || !button || !outcome || replies.length !== 2) return;

  const announcer = createStatusAnnouncer(outcome);
  const [accepted, refused] = replies.map((reply) => reply.textContent);
  let winner = null;
  let pay = null;

  const settle = () => {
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

for (const start of [
  () => arm(".only, .poster h3", { rootMargin: REVEAL_MARGIN, onToggle: false }),
  () => arm(".asks", { rootMargin: "0px", onToggle: true }),
  copying,
  spending,
]) {
  try {
    start();
  } catch (error) {
    console.error(error);
  }
}
