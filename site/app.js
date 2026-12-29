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
const COPY_ANNOUNCE_MS = 50;
const COPY_STATE = Object.freeze({
  idle: Object.freeze({ label: "Copy", status: "" }),
  copied: Object.freeze({ label: "Copied", status: "Copied install commands." }),
  failed: Object.freeze({
    label: "Select it by hand",
    status: "Could not copy. Select the commands by hand.",
  }),
});

function copying() {
  if (typeof navigator.clipboard?.writeText !== "function") return;
  for (const button of document.querySelectorAll("[data-copy]")) {
    const source = document.getElementById(button.dataset.copy ?? "");
    const status = document.getElementById(button.dataset.status ?? "");
    if (!source || !status || status.getAttribute("role") !== "status") continue;
    const text = source.textContent.trim();
    if (!text) continue;

    let attempt = 0;
    let announcedStatus = "";
    let announceTimer;
    let resetTimer;

    const clearTimers = () => {
      clearTimeout(announceTimer);
      clearTimeout(resetTimer);
      announceTimer = undefined;
      resetTimer = undefined;
    };

    const setControl = (state) => {
      button.textContent = state.label;
      status.textContent = state.status;
    };

    button.hidden = false;
    button.addEventListener("click", async () => {
      const current = ++attempt;
      clearTimers();
      setControl(COPY_STATE.idle);

      let next = COPY_STATE.copied;
      try {
        await navigator.clipboard.writeText(text);
      } catch {
        next = COPY_STATE.failed;
      }
      if (current !== attempt) return;

      if (announcedStatus === next.status) {
        button.textContent = next.label;
        announceTimer = setTimeout(() => {
          announceTimer = undefined;
          if (current !== attempt) return;
          status.textContent = next.status;
          announcedStatus = next.status;
        }, COPY_ANNOUNCE_MS);
      } else {
        setControl(next);
        announcedStatus = next.status;
      }

      resetTimer = setTimeout(() => {
        resetTimer = undefined;
        if (current !== attempt) return;
        setControl(COPY_STATE.idle);
        announcedStatus = "";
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
    outcome.textContent = `Wallet ${first} was paid. Wallet ${second} was refused.`;
  };
  const race = (toss) => {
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
