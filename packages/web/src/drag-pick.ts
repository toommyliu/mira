import { bindDrag, createAutoScroll, dragThreshold } from "@ui-sdk/core";
import { onCleanup } from "solid-js";

import { type Keys, mark } from "./targets.ts";

const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));

export function createDragPick(props: {
  row: string;
  view: string;
  order: () => readonly string[];
  picked: () => Keys;
  onPick: (keys: Keys, from: string) => void;
}) {
  let stop: (() => void) | undefined;
  onCleanup(() => stop?.());

  return (event: PointerEvent & { currentTarget: HTMLElement; target: Element }) => {
    if (event.button !== 0 || event.shiftKey || event.pointerType === "touch") return;
    const list = event.currentTarget;
    const rows = () => [...list.querySelectorAll(props.row)];
    const first = event.target.closest(props.row);
    const from = first === null ? undefined : props.order()[rows().indexOf(first)];
    if (first === null || from === undefined) return;
    stop?.();
    const view = list.closest(props.view) ?? list;
    const before = props.picked();
    const on = !before.has(from);
    const corner = first.getBoundingClientRect();
    const grip = { x: event.clientX - corner.left, y: event.clientY - corner.top };
    const pointer = { x: event.clientX, y: event.clientY };
    let reached = "";
    const reach = () => {
      if (!first.isConnected) return;
      const anchor = first.getBoundingClientRect();
      const x = [anchor.left + grip.x, pointer.x];
      const y = [anchor.top + grip.y, pointer.y];
      const order = props.order();
      const keys = rows().flatMap((row, at) => {
        const key = order[at];
        const { left, top, right, bottom } = row.getBoundingClientRect();
        const crossed =
          Math.min(...x) < right &&
          Math.max(...x) >= left &&
          Math.min(...y) < bottom &&
          Math.max(...y) >= top;
        return key !== undefined && crossed ? [key] : [];
      });
      if (keys.join() === reached) return;
      reached = keys.join();
      props.onPick(mark(before, keys, on), from);
    };
    const scroll = createAutoScroll({ onScroll: reach });
    const release = bindDrag(list, event, {
      threshold: dragThreshold,
      cancelOnEscape: true,
      onMove: ({ x, y }) => {
        const { left, top, right, bottom } = view.getBoundingClientRect();
        pointer.x = clamp(x, left, right - 1);
        pointer.y = clamp(y, top, bottom - 1);
        scroll.update((left + right) / 2, pointer.y);
        reach();
      },
      onEnd: (_event, canceled) => {
        scroll.stop();
        if (canceled) props.onPick(before, from);
      },
    });
    stop = () => {
      release();
      scroll.stop();
    };
  };
}
