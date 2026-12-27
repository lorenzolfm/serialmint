const still = matchMedia("(prefers-reduced-motion: reduce)");

function whenSeen(element, then) {
  const watch = new IntersectionObserver(
    (entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return;
      watch.disconnect();
      then();
    },
    { rootMargin: "0px 0px -22% 0px" },
  );
  watch.observe(element);
}

function arm(selector) {
  for (const element of document.querySelectorAll(selector)) {
    if (still.matches) continue;
    element.classList.add("armed");
    whenSeen(element, () => element.classList.add("seen"));
  }
}

function copying() {
  if (!navigator.clipboard) return;
  for (const button of document.querySelectorAll("[data-copy]")) {
    const source = document.getElementById(button.dataset.copy);
    if (!source) continue;
    const status = button.parentElement?.querySelector('[role="status"]');
    let resetTimer;
    button.hidden = false;
    button.addEventListener("click", async () => {
      clearTimeout(resetTimer);
      if (status) status.textContent = "";
      try {
        await navigator.clipboard.writeText(source.textContent.trim());
        button.textContent = "Copied";
        if (status) status.textContent = "Copied install commands.";
      } catch {
        button.textContent = "Select it by hand";
        if (status) status.textContent = "Could not copy. Select the commands by hand.";
      }
      clearTimeout(resetTimer);
      resetTimer = setTimeout(() => {
        button.textContent = "Copy";
        if (status) status.textContent = "";
      }, 2000);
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
  const race = (pay, toss) => {
    winner = Math.random() < 0.5 ? 0 : 1;
    till.classList.add("open");
    pay(winner, { toss, onLand: settle });
  };

  till.addEventListener("arrive", ({ detail: pay }) => {
    if (winner !== null) {
      pay(winner);
      return;
    }
    button.hidden = false;
    button.addEventListener("click", () => {
      if (!till.classList.contains("open")) race(pay, true);
    });
    race(pay, false);
  });
}

for (const start of [() => arm(".only, .poster h3, .asks"), copying, spending]) {
  try {
    start();
  } catch (error) {
    console.error(error);
  }
}
