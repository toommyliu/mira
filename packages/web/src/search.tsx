import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandGroupLabel,
  CommandInput,
  CommandItem,
  CommandList,
} from "@ui-sdk/solid/command";
import { Dialog, DialogBackdrop, DialogContent } from "@ui-sdk/solid/dialog";
import { useShortcut } from "@ui-sdk/solid/shortcuts";
import { Toggle, ToggleGroup } from "@ui-sdk/solid/toggle";
import { For, Show, createMemo, createSignal, untrack } from "solid-js";

import type { Row, Setup } from "./api.ts";
import { blockerText } from "./facts.ts";
import { type Member, blocked, can, keyText, matches, ordersFor } from "./fleet.ts";
import { pageTitle, returnFocus } from "./focus.ts";
import type { View } from "./route.ts";
import type { RunRequest } from "./run.tsx";
import { Scroller } from "./scroller.tsx";
import { Icon, StatusWord, useRemote } from "./ui.tsx";
import { hasWords } from "./words.ts";

export const SEARCH_KEYS = "mod+k";

const KINDS = ["setups", "accounts", "actions"] as const;
type Kind = (typeof KINDS)[number];

const TEXT: Readonly<Record<Kind, { label: string; none: string | null; unmatched: string }>> = {
  accounts: {
    label: "Accounts",
    none: "Add accounts in Manager on your Mac.",
    unmatched: "No accounts match.",
  },
  setups: {
    label: "Setups",
    none: "A setup runs scripts on a group of accounts.",
    unmatched: "No setups match.",
  },
  actions: { label: "Actions", none: null, unmatched: "No actions match." },
};

type Result = {
  key: string;
  name: string;
  note: string | null;
  row: Row | null;
  disabled: boolean;
  choose: View | (() => unknown);
};

type Section = {
  id: Kind | "needsYou";
  kind: Kind;
  total: number;
  results: readonly Result[];
};

export function SearchDialog(props: {
  onClose: () => void;
  onRun: (request: RunRequest) => void;
  onNewSetup: () => void;
}) {
  const remote = useRemote();
  const [query, setQuery] = createSignal("");
  const [only, setOnly] = createSignal<Kind | null>(null);
  const [picked, setPicked] = createSignal<string | null>(null);
  const blockedAtOpen = new Set(
    untrack(() => remote.members())
      .filter((member) => blocked(member.row))
      .map((member) => keyText(member.key)),
  );
  const goBack = returnFocus();
  let leaving = false;
  let field: HTMLElement | undefined;
  let typing = false;
  useShortcut(SEARCH_KEYS, () => props.onClose(), { layer: () => field ?? null });

  const accountResult = (member: Member): Result => ({
    key: remote.memberKey(member.key),
    name: member.name,
    note: member.row.script?.name ?? null,
    row: member.row,
    disabled: false,
    choose: { kind: "member", key: member.key },
  });
  const waitingResult = (member: Member): Result =>
    blocked(member.row)
      ? { ...accountResult(member), note: blockerText(member.row), row: null }
      : accountResult(member);
  const setupResult = (setup: Setup): Result => ({
    key: `setup:${setup.id}`,
    name: setup.name,
    note: setup.summary ?? "No script",
    row: null,
    disabled: false,
    choose: { kind: "overview", scope: { kind: "setup", id: setup.id } },
  });
  const actions = createMemo((): readonly Result[] => {
    const offline = remote.blocked();
    return [
      {
        key: "new-setup",
        name: "New setup",
        note: null,
        row: null,
        disabled: false,
        choose: props.onNewSetup,
      },
      {
        key: "run",
        name: "Run…",
        note: offline,
        row: null,
        disabled: offline !== null,
        choose: () => props.onRun({ kind: "scope", scope: { kind: "all" }, picks: null }),
      },
      {
        key: "launch-all",
        name: "Launch all",
        note: offline,
        row: null,
        disabled: offline !== null || !remote.members().some(({ row }) => can(row, "launch")),
        choose: () =>
          Promise.all(
            ordersFor(remote.members(), remote.fleet(), "launch").map(({ order }) =>
              remote.act(order),
            ),
          ),
      },
    ];
  });

  const sections = createMemo((): readonly Section[] => {
    const words = query();
    const members = remote.members();
    const { setups } = remote.fleet();
    const first = (member: Member) => words.trim() === "" && blockedAtOpen.has(keyText(member.key));
    const waiting = members.filter(first);
    const others = members.filter((member) => !first(member));
    return [
      {
        id: "needsYou",
        kind: "accounts",
        total: waiting.length,
        results: waiting.map(waitingResult),
      },
      {
        id: "setups",
        kind: "setups",
        total: setups.length,
        results: setups
          .filter(({ name, steps }) => hasWords([name, ...steps.map((step) => step.name)], words))
          .map(setupResult),
      },
      {
        id: "accounts",
        kind: "accounts",
        total: others.length,
        results: others.filter((member) => matches(member, words)).map(accountResult),
      },
      {
        id: "actions",
        kind: "actions",
        total: actions().length,
        results: actions().filter(({ name }) => hasWords([name], words)),
      },
    ];
  });
  const shown = createMemo(() => {
    const kind = only();
    return sections().filter(
      (section) => section.results.length > 0 && (kind === null || section.kind === kind),
    );
  });
  const highlighted = createMemo(() => {
    const enabled = shown().flatMap(({ results }) => results.filter(({ disabled }) => !disabled));
    return (enabled.find(({ key }) => key === picked()) ?? enabled[0])?.key ?? null;
  });
  const tally = (kind: Kind | null) => {
    const counted = sections().filter((section) => kind === null || section.kind === kind);
    return {
      total: counted.reduce((sum, { total }) => sum + total, 0),
      found: counted.reduce((sum, { results }) => sum + results.length, 0),
    };
  };
  const empty = () => {
    const kind = only();
    if (kind === null) return "Nothing matches.";
    const { none, unmatched } = TEXT[kind];
    return tally(kind).total === 0 ? (none ?? unmatched) : unmatched;
  };

  return (
    <Dialog
      open
      presentation="auto"
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
    >
      <DialogBackdrop class="backdrop" />
      <DialogContent
        class="dialog mid search-dialog"
        aria-label="Search"
        finalFocus={() => (leaving ? pageTitle() : goBack())}
        onMouseDown={() => {
          typing = document.activeElement === field;
        }}
        onClick={(event) => {
          if (typing && event.detail > 0) field?.focus();
        }}
      >
        <Command
          filter={false}
          value={highlighted()}
          onValueChange={(key, { reason, cancel }) => {
            if (reason === "list-navigation") setPicked(key);
            else cancel();
          }}
          query={query()}
          onQueryChange={(next) => {
            setQuery(next);
            setPicked(null);
          }}
        >
          <div class="search-head">
            <Icon name="search" />
            <CommandInput
              class="search-query"
              ref={(element: HTMLElement) => {
                field = element;
              }}
              aria-label="Search"
            />
          </div>
          <Scroller class="search-results" tabindex={-1}>
            <CommandEmpty class="empty">{empty()}</CommandEmpty>
            <CommandList aria-label="Results">
              <For each={shown()} keyed={(section: Section) => section.id}>
                {(section) => (
                  <CommandGroup>
                    <CommandGroupLabel
                      class="search-label"
                      data-tone={section().id === "needsYou" ? "attention" : undefined}
                    >
                      {section().id === "needsYou" ? "Needs you" : TEXT[section().kind].label}
                    </CommandGroupLabel>
                    <For each={section().results} keyed={(result: Result) => result.key}>
                      {(result) => (
                        <CommandItem
                          class="search-item"
                          value={result().key}
                          disabled={result().disabled}
                          onSelect={() => {
                            const { choose } = result();
                            leaving = typeof choose !== "function";
                            props.onClose();
                            if (typeof choose === "function") choose();
                            else remote.go(choose);
                          }}
                        >
                          <span class="search-name">{result().name}</span>
                          <Show when={result().note}>
                            {(note) => <span class="search-note muted">{note()}</span>}
                          </Show>
                          <Show when={result().row}>{(row) => <StatusWord row={row()} />}</Show>
                        </CommandItem>
                      )}
                    </For>
                  </CommandGroup>
                )}
              </For>
            </CommandList>
          </Scroller>
        </Command>
        <ToggleGroup
          class="pills search-foot"
          aria-label="Show"
          deselectable={false}
          value={[only() ?? "all"]}
          onValueChange={([key]) => {
            setOnly(KINDS.find((kind) => kind === key) ?? null);
            setPicked(null);
          }}
        >
          <Toggle class="pill" value="all">
            All <Count {...tally(null)} />
          </Toggle>
          <For each={KINDS}>
            {(kind) => (
              <Toggle class="pill" value={kind}>
                {TEXT[kind].label} <Count {...tally(kind)} />
              </Toggle>
            )}
          </For>
        </ToggleGroup>
      </DialogContent>
    </Dialog>
  );
}

function Count(props: { total: number; found: number }) {
  return (
    <span class="pill-count tnum" style={{ "min-width": `${String(props.total).length}ch` }}>
      {props.found}
    </span>
  );
}
