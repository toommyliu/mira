const TRAVEL = { x: 84, y: 32 };
const REACH = 160;
const BLINK_FOR = 130;
const BLINK_EVERY = { least: 3000, most: 8000 };
const GLANCE_EVERY = { least: 1500, most: 4000 };
const HOLD_FOR = 2000;

const still = window.matchMedia("(prefers-reduced-motion: reduce)");
const hover = window.matchMedia("(hover: hover)");

function remember(asleep: boolean) {
  try {
    localStorage.setItem("cat-asleep", asleep ? "on" : "off");
  } catch {}
}

function toward(distance: number): number {
  return Math.max(-1, Math.min(1, distance / REACH));
}

function setup() {
  const cat = document.querySelector<HTMLButtonElement>(".cat");
  const gaze = cat?.querySelector<SVGGElement>(".cat-gaze");
  const download = document.querySelector(".landing-download");
  if (!cat || !gaze || !download) return;
  const controller = new AbortController();
  const { signal } = controller;
  document.addEventListener("astro:before-swap", () => controller.abort(), { once: true });

  let blinking = 0;
  let followedAt = 0;

  const isAsleep = () => cat.hasAttribute("data-asleep");
  const isFollowing = () => !isAsleep() && !still.matches;

  const turn = (x: number, y: number) => {
    gaze.style.transform = `translate(${x * TRAVEL.x}px, ${y * TRAVEL.y}px)`;
  };
  const lookAt = (x: number, y: number) => {
    const box = cat.getBoundingClientRect();
    turn(toward(x - (box.left + box.width / 2)), toward(y - (box.top + box.height / 2)));
  };
  const lookAtElement = (element: Element) => {
    const box = element.getBoundingClientRect();
    lookAt(box.left + Math.min(box.width, 240) / 2, box.top + box.height / 2);
  };
  const follow = ({ clientX, clientY }: { clientX: number; clientY: number }) => {
    if (!isFollowing()) return;
    followedAt = performance.now();
    lookAt(clientX, clientY);
  };

  const blink = () => {
    cat.toggleAttribute("data-blink", true);
    blinking = window.setTimeout(() => {
      const isIdle = !hover.matches && performance.now() - followedAt > HOLD_FOR;
      if (isIdle) turn(Math.random() * 2 - 1, -Math.random());
      blinkLater();
    }, BLINK_FOR);
  };
  const blinkLater = () => {
    window.clearTimeout(blinking);
    cat.removeAttribute("data-blink");
    if (!isFollowing() || document.hidden) return;
    const { least, most } = hover.matches ? BLINK_EVERY : GLANCE_EVERY;
    blinking = window.setTimeout(blink, least + Math.random() * (most - least));
  };
  const rest = () => {
    if (isAsleep()) turn(0, 0);
    else lookAtElement(download);
    blinkLater();
  };
  const setAsleep = (asleep: boolean) => {
    cat.toggleAttribute("data-asleep", asleep);
    cat.title = asleep ? "Wake up" : "Go to sleep";
    cat.setAttribute("aria-label", cat.title);
    rest();
  };

  window.addEventListener("pointermove", follow, { passive: true, signal });
  window.addEventListener("pointerdown", follow, { passive: true, signal });
  window.addEventListener("touchmove", ({ touches }) => follow(touches[0]), {
    passive: true,
    signal,
  });
  document.addEventListener(
    "focusin",
    ({ target: focused }) => {
      if (!(focused instanceof Element) || !focused.matches(":focus-visible")) return;
      if (isFollowing()) lookAtElement(focused);
    },
    { signal },
  );
  document.addEventListener("visibilitychange", blinkLater, { signal });
  still.addEventListener("change", rest, { signal });
  cat.addEventListener("click", (event) => {
    setAsleep(!isAsleep());
    remember(isAsleep());
    const isFromPointer = event.detail > 0;
    if (isFromPointer) follow(event);
  });
  signal.addEventListener("abort", () => window.clearTimeout(blinking));

  setAsleep(isAsleep());
}

document.addEventListener("astro:page-load", setup);
