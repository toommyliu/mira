import {
  Menu,
  MenuContent,
  MenuItemIndicator,
  MenuRadioGroup,
  MenuRadioItem,
  MenuTrigger,
} from "@ui-sdk/solid/menu";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { For, createSignal } from "solid-js";

import { Scroller } from "./scroller.tsx";
import { THEMES, type Theme, chooseTheme, shownTheme } from "./theme.ts";
import { Icon, createHoverTip } from "./ui.tsx";

const LABELS: Record<Theme, string> = { system: "System", light: "Light", dark: "Dark" };

export function ThemeMenu() {
  const [theme, setTheme] = createSignal(shownTheme());
  const [open, setOpen] = createSignal(false);
  const hover = createHoverTip();
  const label = () => `Theme: ${LABELS[theme()]}`;
  return (
    <Menu
      onOpenChange={(next) => {
        setOpen(next);
        if (next) hover.controller.close();
      }}
    >
      <Tooltip
        controller={hover.controller}
        onOpenChange={(next, details) => {
          if (next && open()) details.cancel();
          else hover.changed(details.reason);
        }}
        type="label"
      >
        <TooltipTrigger
          onPointerLeave={hover.leave}
          render={(trigger) => (
            <MenuTrigger
              {...trigger}
              class="btn icon theme-trigger"
              data-variant="ghost"
              aria-label={label()}
            />
          )}
        >
          <Icon name={theme()} />
        </TooltipTrigger>
        <TooltipContent class="tip" side="bottom" data-pressed={open() ? "" : undefined}>
          {label()}
        </TooltipContent>
      </Tooltip>
      <MenuContent class="select-list theme-menu" align="end" sideOffset={4}>
        <Scroller class="select-options" tabindex={-1}>
          <MenuRadioGroup<Theme>
            aria-label="Theme"
            value={theme()}
            onValueChange={(next) => {
              setTheme(next);
              chooseTheme(next);
            }}
          >
            <For each={THEMES}>
              {(choice) => (
                <MenuRadioItem class="select-item" value={choice} closeOnSelect>
                  <Icon name={choice} class="muted" />
                  <span class="select-text">{LABELS[choice]}</span>
                  <MenuItemIndicator class="select-check">
                    <Icon name="check" class="small" />
                  </MenuItemIndicator>
                </MenuRadioItem>
              )}
            </For>
          </MenuRadioGroup>
        </Scroller>
      </MenuContent>
    </Menu>
  );
}
