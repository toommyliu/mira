import {
  Select as Root,
  SelectContent,
  SelectItem,
  SelectItemIndicator,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@ui-sdk/solid/select";
import { For, createMemo } from "solid-js";

import { Scroller } from "./scroller.tsx";
import { Icon, flag } from "./ui.tsx";

type Option = { value: string; label: string };

export function Select(props: {
  label: string;
  value: string;
  options: Option[];
  onChange: (value: string) => void;
  invalid: boolean;
}) {
  const options = createMemo(() => props.options);
  const listed = () => options().some((option) => option.value === props.value);
  return (
    <Root
      items={options()}
      value={listed() ? props.value : null}
      placeholder="Choose"
      onValueChange={(value) => {
        if (value !== null) props.onChange(value);
      }}
    >
      <SelectLabel class="field-label">{props.label}</SelectLabel>
      <SelectTrigger
        class="input select"
        // Safari's Tab key skips a button that doesn't set this.
        tabindex={0}
        aria-invalid={flag(props.invalid)}
      >
        <SelectValue class="select-value" />
        <Icon name="down" class="small" />
      </SelectTrigger>
      <SelectContent class="select-list" sideOffset={4}>
        <Scroller class="select-options" tabindex={-1}>
          <For each={options()}>
            {(option) => (
              <SelectItem class="select-item" value={option.value}>
                <span class="select-text">{option.label}</span>
                <SelectItemIndicator class="select-check">
                  <Icon name="check" class="small" />
                </SelectItemIndicator>
              </SelectItem>
            )}
          </For>
        </Scroller>
      </SelectContent>
    </Root>
  );
}
