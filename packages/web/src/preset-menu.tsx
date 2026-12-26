import {
  Menu,
  MenuContent,
  MenuItemIndicator,
  MenuRadioGroup,
  MenuRadioItem,
  MenuTrigger,
} from "@ui-sdk/solid/menu";
import { For, Show } from "solid-js";

import type { Preset, PresetId } from "./api.ts";
import { Scroller } from "./scroller.tsx";
import { Icon } from "./ui.tsx";

const NONE = { id: "", name: "No preset" };

export function PresetMenu(props: {
  label?: string;
  presets: readonly Preset[];
  value: PresetId | null;
  edited: boolean;
  onChange: (id: PresetId | null) => void;
}) {
  const chosen = () => props.presets.find(({ id }) => id === props.value);
  const missing = () => props.value !== null && chosen() === undefined;
  const label = () => props.label ?? "Presets";
  return (
    <div class="presets">
      <Show when={props.edited && chosen() !== undefined}>
        <span class="note">Edited</span>
      </Show>
      <Menu>
        <MenuTrigger
          class="btn"
          data-variant="secondary"
          aria-label={`${label()}: ${missing() ? "Missing preset" : (chosen() ?? NONE).name}`}
        >
          <Icon name={missing() ? "alert" : "bookmark"} />
          <span class="presets-name">
            {missing() ? "Missing preset" : (chosen()?.name ?? "Presets")}
          </span>
          <Icon name="down" class="small" />
        </MenuTrigger>
        <MenuContent class="select-list" align="end" sideOffset={4}>
          <Scroller class="select-options" tabindex={-1}>
            <MenuRadioGroup
              aria-label={label()}
              value={props.value ?? NONE.id}
              onValueChange={(next) =>
                props.onChange(props.presets.find(({ id }) => id === next)?.id ?? null)
              }
            >
              <PresetItem {...NONE} />
              <For each={props.presets} keyed={({ id }) => id}>
                {(preset) => <PresetItem id={preset().id} name={preset().name} />}
              </For>
            </MenuRadioGroup>
          </Scroller>
        </MenuContent>
      </Menu>
    </div>
  );
}

function PresetItem(props: { id: string; name: string }) {
  return (
    <MenuRadioItem class="select-item" value={props.id} closeOnSelect>
      <span class="select-text">{props.name}</span>
      <MenuItemIndicator class="select-check">
        <Icon name="check" class="small" />
      </MenuItemIndicator>
    </MenuRadioItem>
  );
}
