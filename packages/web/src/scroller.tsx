import {
  ScrollArea,
  ScrollAreaContent,
  ScrollAreaScrollbar,
  ScrollAreaThumb,
  ScrollAreaViewport,
} from "@ui-sdk/solid/scroll-area";
import type { JSX } from "@solidjs/web";
import { type ComponentProps, Show, omit } from "solid-js";

import { usePhone } from "./phone.ts";

type Viewport = ComponentProps<typeof ScrollAreaViewport>;

export function Scroller(props: Omit<Viewport, "class"> & { class?: string }) {
  const viewport = omit(props, "class", "children");
  return (
    <ScrollArea class="scroller">
      <ScrollAreaViewport {...viewport} class={`scroller-view ${props.class ?? ""}`}>
        <ScrollAreaContent class="scroller-content">{props.children}</ScrollAreaContent>
      </ScrollAreaViewport>
      <ScrollAreaScrollbar class="scroller-bar">
        <ScrollAreaThumb class="scroller-thumb" />
      </ScrollAreaScrollbar>
    </ScrollArea>
  );
}

// Safari on iPhone focuses a scroller when its text is tapped, and a sheet then scrolls it into view.
// https://github.com/vercel-labs/ui/issues/2530
export function ColumnScroller(props: { class: string; tabindex?: number; children: JSX.Element }) {
  const phone = usePhone();
  return (
    <Show when={phone()} fallback={<Scroller {...props} />}>
      <div class={props.class}>
        <div class="scroller-content">{props.children}</div>
      </div>
    </Show>
  );
}
