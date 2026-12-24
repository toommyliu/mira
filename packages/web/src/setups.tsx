import { Button } from "@ui-sdk/solid/button";
import { Menu, MenuContent, MenuItem, MenuTrigger } from "@ui-sdk/solid/menu";
import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";

import type { Setup } from "./api.ts";
import { fitCount } from "./fit.ts";
import type { Scope } from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { usePhone } from "./phone.ts";
import { hashOf } from "./route.ts";
import { Scroller } from "./scroller.tsx";
import { Act, Icon, useRemote } from "./ui.tsx";

const setupHref = (setup: Setup) =>
  hashOf({ kind: "overview", scope: { kind: "setup", id: setup.id } });

export function SchedulesPaused(props: { scope: Scope | null }) {
  const remote = useRemote();
  const phone = usePhone();
  const setups = () => {
    const { scope } = props;
    const all = remote.fleet().setups;
    return phone() && scope?.kind === "setup" ? all.filter((setup) => setup.id === scope.id) : all;
  };
  const some = (kind: "paused" | "overdue") =>
    setups().some((setup) => setup.planned?.next?.kind === kind);
  const missed = createMemo(() => some("overdue"));
  const paused = createMemo(() => missed() || some("paused"));
  return (
    <Show when={paused()}>
      <div class="banner" role="status">
        <span>
          Schedules are paused because Mira can't open your saved script inputs. Open Mira on your
          Mac to fix this.
          <Show when={missed()}>
            {" "}
            Once it's fixed, missed runs start right away and stop whatever their accounts are
            running.
          </Show>
        </span>
      </div>
    </Show>
  );
}

function SetupLines(props: { setup: Setup }) {
  return (
    <span class="setup-lines">
      <span class="setup-name">{props.setup.name}</span>
      <span class="setup-script">{props.setup.summary ?? "No script"}</span>
    </span>
  );
}

export function ScopePills(props: { scope: Scope; onNewSetup: () => void }) {
  const remote = useRemote();
  const setups = () => remote.fleet().setups;
  const current = createMemo(() => (props.scope.kind === "setup" ? props.scope.id : null));
  const [fits, setFits] = createSignal(Number.POSITIVE_INFINITY);
  const hidden = createMemo(() => setups().slice(fits()));
  let row: HTMLElement | undefined;
  let more: HTMLElement | undefined;
  const measure = () => {
    const nav = row;
    if (nav === undefined || more === undefined) return;
    const width = (element: Element) => element.getBoundingClientRect().width;
    const widths = (selector: string) => [...nav.querySelectorAll(selector)].map(width);
    const gap = Number.parseFloat(getComputedStyle(nav).columnGap) || 0;
    setFits(
      fitCount({
        room: width(nav),
        gap,
        fixed: widths("[data-fixed]")
          .filter((each) => each > 0)
          .reduce((used, each) => used + gap + each, -gap),
        more: width(more),
        widths: widths("[data-setup]"),
      }),
    );
  };
  const contents = createMemo(() =>
    setups()
      .map((setup) => `${setup.id} ${setup.name}`)
      .join("\n"),
  );
  createEffect(contents, measure);
  const resized = new ResizeObserver(measure);
  onCleanup(() => resized.disconnect());
  return (
    <nav
      class="scope-pills"
      aria-label="Scope"
      ref={(element) => {
        row = element;
        resized.observe(element);
      }}
    >
      <a
        class="pill scope-all"
        data-fixed
        href={hashOf({ kind: "overview", scope: { kind: "all" } })}
        aria-current={current() === null ? "page" : undefined}
      >
        All accounts
      </a>
      <For each={setups()} keyed={(setup: Setup) => setup.id}>
        {(setup, at) => (
          <a
            class="pill"
            data-setup
            data-overflow={at() >= fits() ? "" : undefined}
            ref={recoverFocus()}
            href={setupHref(setup())}
            aria-current={current() === setup().id ? "page" : undefined}
          >
            <span class="pill-name">{setup().name}</span>
          </a>
        )}
      </For>
      <Menu>
        <MenuTrigger
          class="pill scope-more"
          ref={(element: HTMLElement) => {
            more = element;
            resized.observe(element);
          }}
          data-overflow={hidden().length === 0 ? "" : undefined}
          aria-current={hidden().some((setup) => setup.id === current()) ? "true" : undefined}
        >
          {hidden().length} more
          <Icon name="down" class="small" />
        </MenuTrigger>
        <MenuContent class="select-list scope-menu" align="end" sideOffset={4}>
          <Scroller class="select-options" tabindex={-1}>
            <For each={hidden()} keyed={(setup: Setup) => setup.id}>
              {(setup) => (
                <MenuItem
                  class="select-item"
                  label={setup().name}
                  render={(item) => (
                    <a
                      {...item}
                      href={setupHref(setup())}
                      aria-current={current() === setup().id ? "page" : undefined}
                    />
                  )}
                >
                  <SetupLines setup={setup()} />
                  <Show when={current() === setup().id}>
                    <Icon name="check" class="small" />
                  </Show>
                </MenuItem>
              )}
            </For>
          </Scroller>
        </MenuContent>
      </Menu>
      <Button class="pill" data-fixed onClick={() => props.onNewSetup()}>
        <Icon name="plus" />
        New setup
      </Button>
    </nav>
  );
}

export function Setups(props: { onNew: () => void }) {
  const remote = useRemote();
  const setups = () => remote.fleet().setups;
  return (
    <section class="setups" aria-labelledby="pane-title" ref={recoverFocus()}>
      <header class="pane-head">
        <div class="pane-title">
          <h1 id="pane-title" tabindex={-1}>
            Setups
          </h1>
        </div>
        <Act offline onPress={props.onNew}>
          <Icon name="plus" />
          New setup
        </Act>
      </header>
      <Show
        when={setups().length > 0}
        fallback={<p class="empty">A setup runs scripts on a group of accounts.</p>}
      >
        <ul class="setup-list">
          <For each={setups()} keyed={(setup: Setup) => setup.id}>
            {(setup) => (
              <li>
                <a class="setup-row" ref={recoverFocus()} href={setupHref(setup())}>
                  <SetupLines setup={setup()} />
                </a>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}
