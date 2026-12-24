import {
  Select as Root,
  SelectContent,
  SelectGroup,
  SelectGroupLabel,
  SelectItem,
  SelectItemIndicator,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@ui-sdk/solid/select";
import { For, Show, createMemo } from "solid-js";

import { Scroller } from "./scroller.tsx";
import { Icon, flag } from "./ui.tsx";

export type Option = { value: string; label: string };
export type OptionGroup = { type: "group"; label: string; items: Option[] };
export type Options = (Option | OptionGroup)[];

export function Select(props: {
  label: string;
  hideLabel?: boolean;
  value: string;
  options: Options;
  onChange: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  invalid?: boolean;
}) {
  const options = createMemo(() => props.options);
  const listed = () =>
    options()
      .flatMap((entry) => ("items" in entry ? entry.items : [entry]))
      .some((option) => option.value === props.value);
  return (
    <Root
      items={options()}
      value={listed() ? props.value : null}
      placeholder={props.placeholder ?? "Choose"}
      disabled={props.disabled ?? false}
      presentation="auto"
      onValueChange={(value) => {
        if (value !== null) props.onChange(value);
      }}
    >
      <Show when={!props.hideLabel}>
        <SelectLabel class="field-label">{props.label}</SelectLabel>
      </Show>
      <SelectTrigger
        class="input select"
        // Safari's Tab key skips a button that doesn't set this.
        tabindex={0}
        aria-label={props.hideLabel ? props.label : undefined}
        aria-invalid={flag(props.invalid ?? false)}
      >
        <SelectValue class="select-value" />
        <Icon name="down" class="small" />
      </SelectTrigger>
      <SelectContent class="select-list" sideOffset={4}>
        <Scroller class="select-options" tabindex={-1}>
          <For each={options()}>
            {(entry) =>
              "items" in entry ? (
                <SelectGroup>
                  <SelectGroupLabel class="select-group">{entry.label}</SelectGroupLabel>
                  <For each={entry.items}>{(option) => <Item option={option} />}</For>
                </SelectGroup>
              ) : (
                <Item option={entry} />
              )
            }
          </For>
        </Scroller>
      </SelectContent>
    </Root>
  );
}

function Item(props: { option: Option }) {
  return (
    <SelectItem class="select-item" value={props.option.value}>
      <span class="select-text">{props.option.label}</span>
      <SelectItemIndicator class="select-check">
        <Icon name="check" class="small" />
      </SelectItemIndicator>
    </SelectItem>
  );
}
