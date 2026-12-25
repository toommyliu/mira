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
import {
  type Keys,
  type QuickPick,
  type RowNote,
  type quickPicks,
  keysOf,
  sweep,
} from "./targets.ts";
import { Act, Icon, useRemote } from "./ui.tsx";

const NONE: Keys = new Set();

const rowsOf = (list: HTMLElement | undefined) => [
  ...(list?.querySelectorAll<HTMLElement>("[data-account]") ?? []),
];

export function AccountPicker(props: {
  pool: readonly Member[];
  picked: Keys;
  onPick: (keys: Keys) => void;
  empty: string;
  quick?: ReturnType<typeof quickPicks>;
  errors?: ReadonlyMap<string, string> | undefined;
  note?: (member: Member, picked: boolean) => RowNote | null;
}) {
  const remote = useRemote();
  let list: HTMLElement | undefined;
  const domKey = (member: Member) => remote.memberKey(member.key);
  const toReal = (dom: string | undefined) => {
    if (dom === undefined) return undefined;
    const found = props.pool.find((member) => domKey(member) === dom);
    return found === undefined ? undefined : keyText(found.key);
  };
  const order = () => props.pool.map(({ key }) => keyText(key));
  keepFocusInOrder(".target-list", order);
  createEffect(
    () => props.errors,
    (errors) =>
      scrollToRow(
        rowsOf(list).find(({ dataset }) => {
          const real = toReal(dataset.account);
          return real !== undefined && errors?.has(real);
        }),
      ),
  );

  let stop: (() => void) | undefined;
  onCleanup(() => stop?.());
  const drag = (event: PointerEvent & { currentTarget: HTMLElement; target: Element }) => {
    const from = toReal(event.target.closest<HTMLElement>("[data-account]")?.dataset.account);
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
      const to = toReal(row?.dataset.account);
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
    <section class="targets" aria-labelledby="target-accounts">
      <div class="column-head">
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
            <span id="target-accounts">Accounts</span>{" "}
            <span class="tnum">
              · {props.picked.size} of {props.pool.length}
            </span>
          </h3>
        </label>
        <Show when={props.quick}>
          {(quick) => (
            <Menu>
              <MenuTrigger class="btn" data-variant="ghost" disabled={props.pool.length === 0}>
                Select
                <Icon name="down" class="small" />
              </MenuTrigger>
              <MenuContent class="select-list" align="end" sideOffset={4}>
                <Scroller class="select-options" tabindex={-1}>
                  <QuickPicks picks={quick().states} onPick={props.onPick} />
                  <Show when={quick().setups.length > 0}>
                    <MenuGroup>
                      <MenuGroupLabel class="select-group">Setups</MenuGroupLabel>
                      <QuickPicks picks={quick().setups} onPick={props.onPick} />
                    </MenuGroup>
                  </Show>
                </Scroller>
              </MenuContent>
            </Menu>
          )}
        </Show>
        <Act
          variant="ghost"
          offline
          disabled={props.picked.size === 0}
          onPress={() => props.onPick(NONE)}
        >
          Clear
        </Act>
      </div>
      <Show when={props.pool.length > 0} fallback={<p class="empty">{props.empty}</p>}>
        <ColumnScroller class="target-list" tabindex={-1}>
          <p class="note targets-hint">Drag down the list to pick several.</p>
          <Listbox
            multiple
            ref={(element: HTMLElement) => {
              list = element;
            }}
            aria-labelledby="target-accounts"
            value={props.pool.filter((member) => props.picked.has(keyText(member.key))).map(domKey)}
            onValueChange={(keys) => {
              const chosen = new Set(keys);
              props.onPick(
                new Set(
                  props.pool
                    .filter((member) => chosen.has(domKey(member)))
                    .map((member) => keyText(member.key)),
                ),
              );
            }}
            onFocusIn={scrollToFocused}
            onPointerDown={drag}
          >
            <For each={props.pool} keyed={({ key }: Member) => keyText(key)}>
              {(member) => {
                const key = () => keyText(member().key);
                const visibleKey = () => domKey(member());
                const picked = () => props.picked.has(key());
                return (
                  <ListboxItem
                    class="target"
                    value={visibleKey()}
                    label={member().name}
                    data-account={visibleKey()}
                    ref={recoverFocus()}
                  >
                    <span class="checkbox" data-checked={picked() ? "" : undefined}>
                      <ListboxItemIndicator class="checkbox-mark">
                        <Icon name="check" />
                      </ListboxItemIndicator>
                    </span>
                    <span class="target-name">{member().name}</span>
                    <Show when={props.note?.(member(), picked())}>
                      {(note) => (
                        <span class={`target-note ${note().change ? "" : "muted"}`}>
                          {note().text}
                        </span>
                      )}
                    </Show>
                    <Show when={props.errors?.get(key())}>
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
