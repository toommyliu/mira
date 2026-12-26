import type { JSX } from "@solidjs/web";
import { createSignal, onCleanup } from "solid-js";

import { flag } from "./ui.tsx";

const INTENT_MS = 600;
const REWIND_MS = 250;
const HOLD_MS = 500;
const PX_PER_MS = 0.06;

export function Marquee(props: { children: JSX.Element }) {
  const [moving, setMoving] = createSignal(false);
  let room!: HTMLElement;
  let text!: HTMLElement;
  let intent: ReturnType<typeof setTimeout> | undefined;
  let animation: Animation | undefined;

  const play = () => {
    const overflow = room.scrollWidth - room.clientWidth;
    if (overflow <= 0 || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    setMoving(true);
    const duration = REWIND_MS + HOLD_MS + overflow / PX_PER_MS;
    const end = `translateX(${-overflow}px)`;
    animation = text.animate(
      [
        { transform: end, easing: "cubic-bezier(0.33, 1, 0.68, 1)" },
        { transform: "none", offset: REWIND_MS / duration },
        { transform: "none", offset: (REWIND_MS + HOLD_MS) / duration },
        { transform: end },
      ],
      { duration, fill: "forwards" },
    );
  };
  const rest = () => {
    clearTimeout(intent);
    animation?.cancel();
    setMoving(false);
  };
  onCleanup(() => {
    clearTimeout(intent);
    animation?.cancel();
  });

  return (
    <span
      class="marquee"
      data-moving={flag(moving())}
      ref={(element) => {
        room = element;
      }}
      onPointerEnter={() => {
        intent = setTimeout(play, INTENT_MS);
      }}
      onPointerLeave={rest}
    >
      <span
        ref={(element) => {
          text = element;
        }}
      >
        {props.children}
      </span>
    </span>
  );
}
