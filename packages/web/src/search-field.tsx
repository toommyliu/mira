import { Input, InputClear, InputGroup } from "@ui-sdk/solid/input";
import { useShortcut, useShortcutHint } from "@ui-sdk/solid/shortcuts";
import { Show } from "solid-js";

import { Icon } from "./ui.tsx";

const FOCUS_KEY = "/";

export function SearchField(props: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  onKeyDown?: (event: KeyboardEvent) => void;
}) {
  let field: HTMLInputElement | undefined;
  useShortcut(
    FOCUS_KEY,
    () => {
      field?.focus();
      field?.select();
    },
    {
      layer: () => field ?? null,
      when: () => !document.activeElement?.closest(".select-list"),
    },
  );
  const hint = useShortcutHint(FOCUS_KEY);
  return (
    <InputGroup class="search">
      <Icon name="search" />
      <Input
        class="search-input"
        type="search"
        aria-label={props.label}
        aria-keyshortcuts={hint.ariaKeyshortcuts()}
        ref={(element) => {
          field = element;
        }}
        value={props.value}
        onValueChange={(value) => props.onChange(value)}
        onKeyDown={(event) => props.onKeyDown?.(event)}
      />
      <InputClear class="search-clear" aria-label="Clear search">
        <Icon name="close" />
      </InputClear>
      <Show when={props.value === ""}>
        <span class="search-keys" aria-hidden="true">
          {hint.text()}
        </span>
      </Show>
    </InputGroup>
  );
}
