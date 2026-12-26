import { bindDrag, dragThreshold } from "@ui-sdk/core";
import { createSignal, onCleanup } from "solid-js";

const OPEN = "mira.sidebar";
const WIDTH = "mira.sidebar-width";
const DEFAULT_WIDTH = 208;
const MIN_WIDTH = 160;
const MAX_WIDTH = 400;
const MIN_STAGE_WIDTH = 320;
const STEP = 8;
const LARGE_STEP = 40;

const widest = () => Math.min(MAX_WIDTH, innerWidth - MIN_STAGE_WIDTH);
const fit = (width: number) => Math.round(Math.min(widest(), Math.max(MIN_WIDTH, width)));

export type SidebarWidth = ReturnType<typeof createSidebarWidth>;

export function createSidebarWidth() {
  let kept = Number(localStorage.getItem(WIDTH)) || DEFAULT_WIDTH;
  const [width, setWidth] = createSignal(localStorage.getItem(OPEN) === "hidden" ? 0 : kept);
  const save = (next: number) => {
    setWidth(next);
    localStorage.setItem(OPEN, next > 0 ? "open" : "hidden");
    if (next === 0) return;
    kept = next;
    localStorage.setItem(WIDTH, String(next));
  };
  return {
    width,
    visible: () => Math.min(width(), widest()),
    open: () => width() > 0,
    css: () => `min(${width()}px, 100% - ${MIN_STAGE_WIDTH}px)`,
    preview: setWidth,
    save,
    toggle: () => save(width() > 0 ? 0 : kept),
  };
}

export function SidebarHandle(props: { sidebar: SidebarWidth; controls: string }) {
  let stop: (() => void) | undefined;
  onCleanup(() => stop?.());

  const drag = (event: PointerEvent & { currentTarget: HTMLElement }) => {
    if (event.button !== 0) return;
    stop?.();
    const before = props.sidebar.width();
    const visible = props.sidebar.visible();
    const grab = event.clientX - visible;
    let next = before;
    stop = bindDrag(event.currentTarget, event, {
      threshold: dragThreshold,
      cancelOnEscape: true,
      onMove: ({ x }) => {
        const to = x - grab;
        const width = to < MIN_WIDTH / 2 ? 0 : fit(to);
        next = width === visible ? before : width;
        props.sidebar.preview(next);
      },
      onEnd: (_event, canceled) => {
        if (canceled) props.sidebar.preview(before);
        else props.sidebar.save(next);
      },
    });
  };

  const resized = (event: KeyboardEvent) => {
    const width = props.sidebar.visible();
    const step = event.shiftKey ? LARGE_STEP : STEP;
    switch (event.key) {
      case "ArrowLeft":
        return fit(width - step);
      case "ArrowRight":
        return fit(width + step);
      case "Home":
        return MIN_WIDTH;
      case "End":
        return widest();
      default:
        return null;
    }
  };
  const press = (event: KeyboardEvent) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    if (event.key === "Enter") {
      event.preventDefault();
      props.sidebar.toggle();
      return;
    }
    const next = props.sidebar.open() ? resized(event) : null;
    if (next === null) return;
    event.preventDefault();
    if (next !== props.sidebar.visible()) props.sidebar.save(next);
  };

  return (
    <div
      class="sidebar-handle"
      role="separator"
      tabindex="0"
      aria-label="Resize sidebar"
      aria-orientation="vertical"
      aria-controls={props.sidebar.open() ? props.controls : undefined}
      aria-valuenow={props.sidebar.width()}
      aria-valuemin={0}
      aria-valuemax={MAX_WIDTH}
      onPointerDown={drag}
      onMouseDown={(event) => event.preventDefault()}
      onKeyDown={press}
      onDblClick={() => props.sidebar.save(fit(DEFAULT_WIDTH))}
    />
  );
}
