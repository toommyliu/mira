import type { ListData } from "@ui-sdk/solid/listbox";
import type { JSX } from "@solidjs/web";
import {
  type Accessor,
  type Component,
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
} from "solid-js";

import type { Entry, ScriptId } from "./api.ts";
import type { folders, lookalikeSources } from "./library.ts";
import { Marquee } from "./marquee.tsx";

const FOLDER_PX = 28;
const BAND_PX = 240;

export type Sources = ReturnType<typeof lookalikeSources>;

export const NO_SOURCES: Sources = new Map();

type Sections = ReturnType<typeof folders>;

type Row = { entry: Entry; index: number; top: number };

export const scriptItems = (sections: Sections): ListData<ScriptId> =>
  sections.map(({ folder, entries }) => ({
    type: "group" as const,
    ...(folder === null ? {} : { label: folder }),
    items: entries.map(({ id, name }) => ({ value: id, label: name })),
  }));

function layOut(sections: Sections, rowPx: number) {
  let height = 0;
  let index = 0;
  const placed = sections.map(({ folder, entries }) => {
    const top = height;
    if (folder !== null) height += FOLDER_PX;
    const rows = entries.map((entry): Row => {
      const row = { entry, index: index++, top: height };
      height += rowPx;
      return row;
    });
    return { folder, top, rows };
  });
  return { placed, height };
}

export function ScriptRows(props: {
  sections: Sections;
  sources: Sources;
  rowPx: number;
  kept: ScriptId | null;
  Group: Component<{ children: JSX.Element }>;
  GroupLabel: Component<{ class: string; style: JSX.CSSProperties; children: JSX.Element }>;
  children: (
    row: Accessor<{ entry: Entry; index: number; style: JSX.CSSProperties }>,
    name: JSX.Element,
  ) => JSX.Element;
}) {
  let box!: HTMLDivElement;
  const [band, setBand] = createSignal(0);
  const [viewPx, setViewPx] = createSignal(0);
  createEffect(
    () => undefined,
    () => {
      const scroller = box.closest<HTMLElement>(".scroller-view");
      if (scroller === null) return;
      const scrolled = () => setBand(Math.floor(scroller.scrollTop / BAND_PX));
      const measure = () => {
        scrolled();
        setViewPx(scroller.clientHeight);
      };
      const resized = new ResizeObserver(measure);
      measure();
      resized.observe(scroller);
      scroller.addEventListener("scroll", scrolled, { passive: true });
      return () => {
        resized.disconnect();
        scroller.removeEventListener("scroll", scrolled);
      };
    },
  );
  const layout = createMemo(() => layOut(props.sections, props.rowPx));
  const drawn = createMemo(() => {
    const from = (band() - 1) * BAND_PX;
    const to = (band() + 2) * BAND_PX + viewPx();
    return layout().placed.flatMap(({ rows, ...section }) => {
      const near = rows.filter(
        ({ entry, top }) => entry.id === props.kept || (top + props.rowPx > from && top < to),
      );
      return near.length === 0 ? [] : [{ ...section, rows: near }];
    });
  });
  const list = (section: Accessor<{ rows: readonly Row[] }>) => (
    <For each={section().rows} keyed={({ entry }) => entry.id}>
      {(row) =>
        props.children(
          () => ({
            entry: row().entry,
            index: row().index,
            style: { top: `${row().top}px`, height: `${props.rowPx}px` },
          }),
          <>
            <span class="script-name">{row().entry.name}</span>
            <Show when={props.sources.get(row().entry.id)}>
              {(source) => <span class="muted script-source">{source()}</span>}
            </Show>
          </>,
        )
      }
    </For>
  );
  return (
    <div
      class="script-rows"
      style={{ height: `${layout().height}px` }}
      ref={(element) => {
        box = element;
      }}
    >
      <For each={drawn()} keyed={({ folder }) => folder}>
        {(section) => (
          <Show when={section().folder} fallback={list(section)}>
            {(folder) => (
              <props.Group>
                <props.GroupLabel
                  class="folder"
                  style={{ top: `${section().top}px`, height: `${FOLDER_PX}px` }}
                >
                  <Marquee>{folder()}</Marquee>
                </props.GroupLabel>
                {list(section)}
              </props.Group>
            )}
          </Show>
        )}
      </For>
    </div>
  );
}
