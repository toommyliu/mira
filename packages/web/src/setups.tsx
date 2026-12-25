import { For, Show, createMemo } from "solid-js";

import type { Setup } from "./api.ts";
import type { Scope } from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { usePhone } from "./phone.ts";
import type { View } from "./route.ts";
import { Act, Icon, PaneTop, useRemote } from "./ui.tsx";

const setupView = (setup: Setup): View => ({
  kind: "overview",
  scope: { kind: "setup", id: setup.id },
});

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

export function SidebarSetups(props: {
  scope: Scope | null;
  at: "page" | "true";
  onNew: () => void;
}) {
  const remote = useRemote();
  const setups = () => remote.fleet().setups;
  const open = (setup: Setup) => props.scope?.kind === "setup" && props.scope.id === setup.id;
  return (
    <>
      <div class="section">
        <h2>Setups</h2>
        <Act variant="ghost" class="icon" offline label="New setup" onPress={props.onNew}>
          <Icon name="plus" />
        </Act>
      </div>
      <For
        each={setups()}
        keyed={(setup: Setup) => setup.id}
        fallback={<p class="section-note">A setup runs scripts on a group of accounts.</p>}
      >
        {(setup) => (
          <a
            class="nav setup-nav"
            ref={recoverFocus()}
            href={remote.path(setupView(setup()))}
            aria-current={open(setup()) ? props.at : undefined}
          >
            <SetupLines setup={setup()} />
          </a>
        )}
      </For>
    </>
  );
}

export function Setups(props: { onNew: () => void }) {
  const remote = useRemote();
  const setups = () => remote.fleet().setups;
  return (
    <section class="setups" aria-labelledby="pane-title" ref={recoverFocus()}>
      <PaneTop>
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
      </PaneTop>
      <SchedulesPaused scope={null} />
      <Show
        when={setups().length > 0}
        fallback={<p class="empty">A setup runs scripts on a group of accounts.</p>}
      >
        <ul class="setup-list">
          <For each={setups()} keyed={(setup: Setup) => setup.id}>
            {(setup) => (
              <li>
                <a class="setup-row" ref={recoverFocus()} href={remote.path(setupView(setup()))}>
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
