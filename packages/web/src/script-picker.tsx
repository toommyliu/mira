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
import { For, Show, createSignal } from "solid-js";

import type { Entry, Library, ScriptId } from "./api.ts";
import { folders, lookalikeSources, matchesScript } from "./library.ts";
import { Marquee } from "./marquee.tsx";
import { Scroller } from "./scroller.tsx";
import { Icon, flag } from "./ui.tsx";

export type Shelf = {
  entries: ReadonlyMap<ScriptId, Entry>;
  sections: ReturnType<typeof folders>;
  sources: ReturnType<typeof lookalikeSources>;
};

export const shelfOf = (library: Library): Shelf => ({
  entries: new Map(library.entries.map((entry) => [entry.id, entry])),
  sections: folders(library.entries),
  sources: lookalikeSources(library),
});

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
  return (
    <Select
      value={props.value}
      onOpenChange={setOpen}
      filter={({ value }, query) => {
        const entry = props.shelf?.entries.get(value);
        return entry !== undefined && matchesScript(entry, query);
      }}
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
            <For each={open() ? props.shelf?.sections : []} keyed={({ folder }) => folder}>
              {(section) => (
                <Show
                  when={section().folder}
                  fallback={<Scripts entries={section().entries} shelf={props.shelf} />}
                >
                  {(folder) => (
                    <SelectGroup>
                      <SelectGroupLabel class="folder">
                        <Marquee>{folder()}</Marquee>
                      </SelectGroupLabel>
                      <Scripts entries={section().entries} shelf={props.shelf} />
                    </SelectGroup>
                  )}
                </Show>
              )}
            </For>
          </SelectList>
        </Scroller>
      </SelectContent>
    </Select>
  );
}

function Scripts(props: { entries: readonly Entry[]; shelf: Shelf | null }) {
  return (
    <For each={props.entries} keyed={({ id }) => id}>
      {(entry) => (
        <SelectItem class="select-item" value={entry().id} label={entry().name}>
          <span class="script-name">{entry().name}</span>
          <Show when={props.shelf?.sources.get(entry().id)}>
            {(source) => <span class="muted script-source">{source()}</span>}
          </Show>
          <SelectItemIndicator class="select-check">
            <Icon name="check" class="small" />
          </SelectItemIndicator>
        </SelectItem>
      )}
    </For>
  );
}
