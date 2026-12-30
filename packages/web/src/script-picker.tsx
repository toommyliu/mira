import {
  Select,
  SelectContent,
  SelectEmpty,
  SelectGroup,
  SelectGroupLabel,
  SelectInput,
  SelectItem,
  SelectItemIndicator,
  SelectList,
  SelectTrigger,
} from "@ui-sdk/solid/select";
import type { JSX } from "@solidjs/web";
import { createMemo, createSignal } from "solid-js";

import type { Entry, Library, ScriptId } from "./api.ts";
import { folders, lookalikeSources, searchScripts } from "./library.ts";
import { NO_SOURCES, ScriptRows, scriptItems } from "./script-rows.tsx";
import { Scroller } from "./scroller.tsx";
import { Icon, flag } from "./ui.tsx";

export type Shelf = {
  entries: ReadonlyMap<ScriptId, Entry>;
  sources: ReturnType<typeof lookalikeSources>;
};

export const shelfOf = (library: Library): Shelf => ({
  entries: new Map(library.entries.map((entry) => [entry.id, entry])),
  sources: lookalikeSources(library),
});

const ROW_PX = matchMedia("(pointer: coarse)").matches ? 40 : 28;

export function ScriptPicker(props: {
  label: string;
  class: string;
  shelf: Shelf | null;
  value: ScriptId | null;
  invalid?: boolean;
  onPick: (entry: Entry) => void;
  children: JSX.Element;
}) {
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const [highlighted, setHighlighted] = createSignal<ScriptId | null>(null);
  const sections = createMemo(() =>
    open() ? folders(searchScripts([...(props.shelf?.entries.values() ?? [])], query())) : [],
  );
  const items = createMemo(() => scriptItems(sections()));
  return (
    <Select
      value={props.value}
      onOpenChange={setOpen}
      items={items()}
      filter={false}
      query={query()}
      onQueryChange={setQuery}
      onHighlight={setHighlighted}
      onValueChange={(id, details) => {
        details.cancel();
        const entry = id === null ? undefined : props.shelf?.entries.get(id);
        if (entry !== undefined) props.onPick(entry);
      }}
    >
      <SelectTrigger
        class={props.class}
        // Safari's Tab key skips a button that doesn't set this.
        tabindex={0}
        aria-label={props.label}
        aria-invalid={flag(props.invalid ?? false)}
      >
        {props.children}
      </SelectTrigger>
      <SelectContent class="select-list script-list" sideOffset={4}>
        <div class="search">
          <Icon name="search" />
          <SelectInput
            class="search-input"
            aria-label="Search scripts"
            placeholder="Search scripts"
          />
        </div>
        <SelectEmpty class="empty">
          {props.shelf === null ? "Scripts haven't loaded." : "No scripts match."}
        </SelectEmpty>
        <Scroller class="select-options" tabindex={-1}>
          <SelectList>
            <ScriptRows
              sections={sections()}
              sources={props.shelf?.sources ?? NO_SOURCES}
              rowPx={ROW_PX}
              kept={highlighted()}
              Group={SelectGroup}
              GroupLabel={SelectGroupLabel}
            >
              {(row, name) => (
                <SelectItem
                  class="select-item"
                  value={row().entry.id}
                  label={row().entry.name}
                  index={row().index}
                  style={row().style}
                >
                  {name}
                  <SelectItemIndicator class="select-check">
                    <Icon name="check" class="small" />
                  </SelectItemIndicator>
                </SelectItem>
              )}
            </ScriptRows>
          </SelectList>
        </Scroller>
      </SelectContent>
    </Select>
  );
}
