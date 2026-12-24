import {
  ScrollArea,
  ScrollAreaContent,
  ScrollAreaScrollbar,
  ScrollAreaThumb,
  ScrollAreaViewport,
} from "@ui-sdk/solid/scroll-area";
import { type ComponentProps, omit } from "solid-js";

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
