import {
  type ReorderDraft,
  createChange,
  createReorder,
  definePrimitive,
  keepFocus,
} from "@ui-sdk/core";
import { createParts } from "@ui-sdk/solid/primitive";

type Options = {
  value: string[];
  onValueChange: (value: string[]) => void;
  itemLabel: (key: string) => string;
};

const sortable = definePrimitive({
  name: "sortable",
  options: { value: "list", onValueChange: "callback", itemLabel: "action" },
  controlled: ["value"],
  state: ({ value }: Options): { value: string[]; moving: ReorderDraft | null } => ({
    value,
    moving: null,
  }),
  sync: ({ value }) => ({ value }),
  api: (context) => {
    const change = createChange(context);
    const reorder = createReorder(context, {
      slot: "item",
      key: "value",
      draft: "moving",
      preview: true,
      set: (value, details) => change("value", value, details),
      label: (key) => context.options().itemLabel(key),
    });
    return {
      reorder,
      shortcut(event: KeyboardEvent, el: HTMLElement, key: string) {
        if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
        const order = context.store.get().value;
        const popupOpen = el.querySelector('[aria-expanded="true"]') !== null;
        if (order.length < 2 || popupOpen) return;
        event.preventDefault();
        event.stopPropagation();
        const to = order.indexOf(key) + (event.key === "ArrowUp" ? -1 : 1);
        if (to < 0 || to >= order.length || !reorder.move(key, to)) return;
        const { target } = event;
        if (target instanceof HTMLElement) keepFocus(() => target);
      },
    };
  },
  slots: (slot) => ({
    root: slot<{}, { order: string[] }>({
      state: (state, { api }) => ({ order: api.reorder.order(state) }),
    }),
    item: slot<{ value: string }>({
      props: { value: "string" },
      attrs: (state, { api, key }) => ({
        "data-moving": api.reorder.moving(state, key) ? "" : undefined,
        "data-dragging": api.reorder.dragging(state, key) ? "" : undefined,
      }),
      bind: (el, part) => {
        const { api, key } = part;
        const shortcut = (event: KeyboardEvent) => api.shortcut(event, el, key);
        // Captured, because a select's trigger opens its list on Alt+ArrowDown.
        el.addEventListener("keydown", shortcut, true);
        const leave = api.reorder.bind(el, part);
        return () => {
          leave();
          el.removeEventListener("keydown", shortcut, true);
        };
      },
    }),
    grip: slot<{ value?: string }>({
      props: { value: { kind: "string", from: "item" } },
      attrs: () => ({ type: "button", style: "touch-action:none" }),
      on: {
        keydown: (event, { api, key }) => api.reorder.keydown(event, key),
        focusout: (event, { api }) => {
          if (event.relatedTarget !== null) api.reorder.drop();
        },
        pointerdown: (event, { api, key }) => api.reorder.pointerdown(event, key),
      },
    }),
  }),
});

export const {
  Root: Sortable,
  Item: SortableItem,
  Grip: SortableGrip,
} = createParts(sortable, { root: "ol", item: "li", grip: "button" });
