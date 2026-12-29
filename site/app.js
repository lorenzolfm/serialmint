const still = matchMedia("(prefers-reduced-motion: reduce)");

function whenSeen(element, then, rootMargin = "0px 0px -22% 0px") {
  const watch = new IntersectionObserver(
    (entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return;
      watch.disconnect();
      then();
    },
    { rootMargin },
  );
  watch.observe(element);
}

function arm(selector, rootMargin = "0px 0px -22% 0px") {
  if (still.matches || typeof IntersectionObserver !== "function") return;
  for (const element of document.querySelectorAll(selector)) {
    element.classList.add("armed");
    whenSeen(element, () => element.classList.add("seen"), rootMargin);
  }
}

function asking() {
  arm(".asks", "0px");
  for (const element of document.querySelectorAll(".asks")) {
    if (!element.classList.contains("armed")) continue;
    element.addEventListener("toggle", () => element.classList.add("seen"), {
      capture: true,
      once: true,
    });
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

for (const start of [() => arm(".only, .poster h3"), asking, copying, spending]) {
  try {
    start();
  } catch (error) {
    console.error(error);
  }
}
