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
    button.hidden = false;
    button.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(source.textContent.trim());
        button.textContent = "Copied";
      } catch {
        button.textContent = "Select it by hand";
      }
      setTimeout(() => {
        button.textContent = "Copy";
      }, 2000);
    });
  }
}

function spending() {
  const till = document.getElementById("till");
  const button = document.getElementById("spend");
  const outcome = document.getElementById("outcome");
  const sides = [...(till?.querySelectorAll(".side") ?? [])];
  const record = till?.querySelector(".record");
  if (!till || !button || !outcome || !record || sides.length !== 2) return;

  const replies = sides.map((side) => side.querySelector(".reply"));
  const coins = sides.map((side) => side.querySelector("img"));
  const [accepted, refused] = replies.map((reply) => reply.innerHTML);
  let busy = false;

  const settle = (winner) => {
    replies.forEach((reply, side) => {
      const won = side === winner;
      reply.innerHTML = won ? accepted : refused;
      reply.classList.toggle("won", won);
      reply.classList.toggle("lost", !won);
    });
    till.classList.remove("open");
  };

  const roll = (coin, side, won) => {
    const from = coin.getBoundingClientRect();
    const to = record.getBoundingClientRect();
    const sideways = Math.abs(to.left + to.width / 2 - from.left - from.width / 2) > from.width / 2;
    const way = side === 0 ? 1 : -1;
    const x = sideways ? to.left + to.width / 2 - from.left - from.width / 2 : 0;
    const y = to.top + to.height / 2 - from.top - from.height / 2;
    const turn = way * (won ? 360 : 300);
    const at = (part, spin, size, opacity, offset, easing) => ({
      transform: `translate(${x * part}px, ${y * part}px) rotate(${turn * spin}deg) scale(${size})`,
      opacity,
      offset,
      easing,
    });
    const steps = won
      ? [
          at(0, 0, 1, 1, 0, "cubic-bezier(.5,0,.9,.6)"),
          at(1, 1, 0.42, 1, 0.42, "ease-out"),
          at(1, 1, 0.3, 0, 0.5, "linear"),
          at(0, 0, 0.8, 0, 0.8, "ease-out"),
          at(0, 0, 1, 1, 1),
        ]
      : [
          at(0, 0, 1, 1, 0, "cubic-bezier(.5,0,.9,.6)"),
          at(0.72, 0.9, 0.62, 1, 0.45, "cubic-bezier(.1,.7,.3,1)"),
          at(-0.05, -0.1, 1, 1, 0.88, "ease-in-out"),
          at(0, 0, 1, 1, 1),
        ];
    return coin.animate(steps, { duration: 1500 }).finished;
  };

  const race = async () => {
    if (busy) return;
    busy = true;
    const winner = Math.random() < 0.5 ? 0 : 1;
    if (!still.matches) {
      till.classList.add("open");
      setTimeout(() => settle(winner), 640);
      await Promise.allSettled(coins.map((coin, side) => roll(coin, side, side === winner)));
    }
    settle(winner);
    const [first, second] = winner === 0 ? ["A", "B"] : ["B", "A"];
    outcome.textContent = `Wallet ${first} got its signatures. Wallet ${second} was refused.`;
    busy = false;
  };

  button.hidden = false;
  button.addEventListener("click", race);
  if (!still.matches) whenSeen(till, race);
}

for (const start of [() => arm(".only, .poster h3, .asks"), copying, spending]) {
  try {
    start();
  } catch (error) {
    console.error(error);
  }
}
