import { Toggle } from "@ui-sdk/solid/toggle";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";

import { Icon, createHoverTip } from "./ui.tsx";

export function RedactToggle(props: { on: boolean; onChange: (on: boolean) => void }) {
  const hover = createHoverTip();
  return (
    <Tooltip
      controller={hover.controller}
      onOpenChange={(_, details) => hover.changed(details.reason)}
      type="label"
    >
      <TooltipTrigger
        onPointerLeave={hover.leave}
        render={(trigger) => (
          <Toggle
            {...trigger}
            class="btn icon redact-trigger"
            data-variant="ghost"
            aria-label="Redact"
            pressed={props.on}
            onPressedChange={(on) => props.onChange(on)}
          />
        )}
      >
        <Icon name={props.on ? "redacted" : "visible"} />
      </TooltipTrigger>
      <TooltipContent class="tip" side="bottom" data-pressed={hover.pressed()}>
        Redact
      </TooltipContent>
    </Tooltip>
  );
}
