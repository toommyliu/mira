import { bindDrag, createAutoScroll, dragThreshold } from "@ui-sdk/core";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import { Listbox, ListboxItem, ListboxItemIndicator } from "@ui-sdk/solid/listbox";
import {
  Menu,
  MenuContent,
  MenuGroup,
  MenuGroupLabel,
  MenuItem,
  MenuTrigger,
} from "@ui-sdk/solid/menu";
import { For, Show, createEffect, onCleanup } from "solid-js";

import { type Member, keyText } from "./fleet.ts";
import { keepFocusInOrder, recoverFocus, scrollToFocused, scrollToRow } from "./focus.ts";
import { ColumnScroller, Scroller } from "./scroller.tsx";
import { type Keys, type QuickPick, type quickPicks, keysOf, rowNote, sweep } from "./targets.ts";
import { Act, Icon } from "./ui.tsx";

const NONE: Keys = new Set();

const rowsOf = (list: HTMLElement | undefined) => [
  ...(list?.querySelectorAll<HTMLElement>("[data-account]") ?? []),
];

export function RunAccounts(props: {
  pool: readonly Member[];
  quick: ReturnType<typeof quickPicks>;
  picked: Keys;
  errors: ReadonlyMap<string, string>;
  onPick: (keys: Keys) => void;
}) {
  let list: HTMLElement | undefined;
  const order = () => props.pool.map(({ key }) => keyText(key));
  keepFocusInOrder(".target-list", order);
  createEffect(
    () => props.errors,
    (errors) => scrollToRow(rowsOf(list).find(({ dataset }) => errors.has(dataset.account ?? ""))),
  );

  let stop: (() => void) | undefined;
  onCleanup(() => stop?.());
  const drag = (event: PointerEvent & { currentTarget: HTMLElement; target: Element }) => {
    const from = event.target.closest<HTMLElement>("[data-account]")?.dataset.account;
    if (from === undefined || event.button !== 0 || event.shiftKey) return;
    if (event.pointerType === "touch") return;
    stop?.();
    const list = event.currentTarget;
    const view = list.closest(".target-list") ?? list;
    const before = props.picked;
    let pointer = event.clientY;
    let reached: string | undefined;
    const reach = () => {
      const { top, bottom } = view.getBoundingClientRect();
      const y = Math.min(bottom, Math.max(top, pointer));
      const rows = rowsOf(list);
      const row = rows.findLast((each) => each.getBoundingClientRect().top <= y) ?? rows[0];
      const to = row?.dataset.account;
      if (to === undefined || to === reached) return;
      reached = to;
      props.onPick(sweep(order(), before, from, to));
    };
    const scroll = createAutoScroll({ onScroll: reach });
    const release = bindDrag(list, event, {
      threshold: dragThreshold,
      cancelOnEscape: true,
      onMove: ({ y }) => {
        const { left, width, top, bottom } = view.getBoundingClientRect();
        pointer = y;
        scroll.update(left + width / 2, Math.min(bottom - 1, Math.max(top, y)));
        reach();
      },
      onEnd: (_event, canceled) => {
        scroll.stop();
        if (canceled) props.onPick(before);
      },
    });
    stop = () => {
      release();
      scroll.stop();
    };
  };

  return (
    <section class="targets" aria-labelledby="run-accounts">
      <div class="targets-head">
        <label class="targets-all">
          <Checkbox
            class="checkbox"
            aria-label="All accounts"
            disabled={props.pool.length === 0}
            checked={
              props.picked.size > 0 &&
              (props.picked.size === props.pool.length ? true : "indeterminate")
            }
            onCheckedChange={(checked) =>
              props.onPick(checked === true ? keysOf(props.pool) : NONE)
            }
          >
            <CheckboxIndicator class="checkbox-mark">
              {(state) => <Icon name={state.indeterminate ? "some" : "check"} />}
            </CheckboxIndicator>
          </Checkbox>
          <h3 class="field-label">
            <span id="run-accounts">Accounts</span>{" "}
            <span class="tnum">
              · {props.picked.size} of {props.pool.length}
            </span>
          </h3>
        </label>
        <Menu>
          <MenuTrigger class="btn" data-variant="ghost" disabled={props.pool.length === 0}>
            Select
            <Icon name="down" class="small" />
          </MenuTrigger>
          <MenuContent class="select-list" align="end" sideOffset={4}>
            <Scroller class="select-options" tabindex={-1}>
              <QuickPicks picks={props.quick.states} onPick={props.onPick} />
              <Show when={props.quick.setups.length > 0}>
                <MenuGroup>
                  <MenuGroupLabel class="select-group">Setups</MenuGroupLabel>
                  <QuickPicks picks={props.quick.setups} onPick={props.onPick} />
                </MenuGroup>
              </Show>
            </Scroller>
          </MenuContent>
        </Menu>
        <Act
          variant="ghost"
          offline
          disabled={props.picked.size === 0}
          onPress={() => props.onPick(NONE)}
        >
          Clear
        </Act>
      </div>
      <Show
        when={props.pool.length > 0}
        fallback={<p class="empty">No accounts here can run scripts.</p>}
      >
        <ColumnScroller class="target-list" tabindex={-1}>
          <p class="note targets-hint">Drag down the list to pick several.</p>
          <Listbox
            multiple
            ref={(element: HTMLElement) => {
              list = element;
            }}
            aria-labelledby="run-accounts"
            value={[...props.picked]}
            onValueChange={(keys) => props.onPick(new Set(keys))}
            onFocusIn={scrollToFocused}
            onPointerDown={drag}
          >
            <For each={props.pool} keyed={({ key }: Member) => keyText(key)}>
              {(member) => {
                const key = () => keyText(member().key);
                const picked = () => props.picked.has(key());
                return (
                  <ListboxItem
                    class="target"
                    value={key()}
                    label={member().name}
                    data-account={key()}
                    ref={recoverFocus()}
                  >
                    <span class="checkbox" data-checked={picked() ? "" : undefined}>
                      <ListboxItemIndicator class="checkbox-mark">
                        <Icon name="check" />
                      </ListboxItemIndicator>
                    </span>
                    <span class="target-name">{member().name}</span>
                    <Show when={rowNote(member(), picked())}>
                      {(note) => (
                        <span class={`target-note ${note().change ? "" : "muted"}`}>
                          {note().text}
                        </span>
                      )}
                    </Show>
                    <Show when={props.errors.get(key())}>
                      {(error) => <span class="target-error error">{error()}</span>}
                    </Show>
                  </ListboxItem>
                );
              }}
            </For>
          </Listbox>
        </ColumnScroller>
      </Show>
    </section>
  );
}

function QuickPicks(props: { picks: readonly QuickPick[]; onPick: (keys: Keys) => void }) {
  return (
    <For each={props.picks} keyed={({ key }: QuickPick) => key}>
      {(pick) => (
        <MenuItem
          class="select-item"
          label={pick().label}
          disabled={pick().members.size === 0}
          onSelect={() => props.onPick(pick().members)}
        >
          <span class="select-text">{pick().label}</span>
          <span class="muted tnum">{pick().members.size}</span>
        </MenuItem>
      )}
    </For>
  );
}
