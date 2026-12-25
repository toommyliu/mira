import { Menu, MenuContent, MenuItem, MenuSeparator, MenuTrigger } from "@ui-sdk/solid/menu";
import { For, Show, createMemo, createSignal, onCleanup } from "solid-js";

import type { Setup, SetupId } from "./api.ts";
import type { Scope } from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { usePhone } from "./phone.ts";
import type { View } from "./route.ts";
import { Act, ConfirmOrders, type Confirmation, Icon, PaneTop, useRemote } from "./ui.tsx";

const setupView = (id: SetupId): View => ({ kind: "overview", scope: { kind: "setup", id } });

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

function SetupMenu(props: { setup: Setup; onEdit: () => void; onDelete: () => void }) {
  const remote = useRemote();
  const recover = recoverFocus();
  let trigger: HTMLElement | undefined;
  let opening = 0;
  const moveOn = () => {
    opening += 1;
  };
  onCleanup(moveOn);
  const leaveTo = (dialog: () => void) => {
    trigger?.focus();
    dialog();
  };
  const duplicate = async () => {
    const asked = opening;
    const { accountsRevision } = remote.fleet();
    const sent = await remote.act({
      type: "duplicate_setup",
      setupId: props.setup.id,
      accountsRevision,
    });
    if (asked === opening && sent.kind === "ok" && sent.setupId !== null) {
      remote.go(setupView(sent.setupId));
    }
  };
  return (
    <Menu onOpenChange={moveOn}>
      <MenuTrigger
        class="btn icon setup-more"
        data-variant="ghost"
        aria-label={`${props.setup.name} actions`}
        disabled={remote.blocked() !== null}
        focusableWhenDisabled
        ref={(element: HTMLElement) => {
          trigger = element;
          recover(element);
        }}
      >
        <Icon name="more" />
      </MenuTrigger>
      <MenuContent class="select-list menu" align="end" sideOffset={4}>
        <MenuItem class="select-item" onSelect={() => leaveTo(props.onEdit)}>
          Edit
        </MenuItem>
        <MenuItem class="select-item" onSelect={duplicate}>
          Duplicate
        </MenuItem>
        <MenuSeparator class="menu-separator" />
        <MenuItem class="select-item" destructive onSelect={() => leaveTo(props.onDelete)}>
          Delete…
        </MenuItem>
      </MenuContent>
    </Menu>
  );
}

function SetupItem(props: {
  class: string;
  setup: Setup;
  current?: "page" | "true" | undefined;
  onEdit: (id: SetupId) => void;
  onDelete: (asked: Confirmation) => void;
}) {
  const remote = useRemote();
  const askDelete = () => {
    const { id, name } = props.setup;
    const { accountsRevision, instance } = remote.fleet();
    props.onDelete({
      instance,
      orders: [{ type: "delete_setup", setupId: id, accountsRevision }],
      title: `Delete ${name}?`,
      body: `The accounts in ${name} stay in Mira. Only the setup is deleted.`,
      confirm: "Delete setup",
    });
  };
  return (
    <div class="setup-item">
      <a
        class={props.class}
        ref={recoverFocus()}
        href={remote.path(setupView(props.setup.id))}
        aria-current={props.current}
      >
        <SetupLines setup={props.setup} />
      </a>
      <SetupMenu
        setup={props.setup}
        onEdit={() => props.onEdit(props.setup.id)}
        onDelete={askDelete}
      />
    </div>
  );
}

export function SidebarSetups(props: {
  scope: Scope | null;
  at: "page" | "true";
  onNew: () => void;
  onEdit: (id: SetupId) => void;
}) {
  const remote = useRemote();
  const [deleting, setDeleting] = createSignal<Confirmation | null>(null);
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
          <SetupItem
            class="nav setup-nav"
            setup={setup()}
            current={open(setup()) ? props.at : undefined}
            onEdit={props.onEdit}
            onDelete={setDeleting}
          />
        )}
      </For>
      <ConfirmOrders confirmation={deleting()} onClose={() => setDeleting(null)} />
    </>
  );
}

export function Setups(props: { onNew: () => void; onEdit: (id: SetupId) => void }) {
  const remote = useRemote();
  const [deleting, setDeleting] = createSignal<Confirmation | null>(null);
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
                <SetupItem
                  class="setup-row"
                  setup={setup()}
                  onEdit={props.onEdit}
                  onDelete={setDeleting}
                />
              </li>
            )}
          </For>
        </ul>
      </Show>
      <ConfirmOrders confirmation={deleting()} onClose={() => setDeleting(null)} />
    </section>
  );
}
