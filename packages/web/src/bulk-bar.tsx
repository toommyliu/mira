import { useShortcut } from "@ui-sdk/solid/shortcuts";
import { For, Show, createMemo } from "solid-js";

import { ServerDialog } from "./blocker.tsx";
import { BULK, type BulkAction, bulkQuestion, canBulk } from "./bulk.ts";
import { count } from "./facts.ts";
import { type Member, keyText } from "./fleet.ts";
import { usePhone } from "./phone.ts";
import { type Keys, eligible, keysOf } from "./targets.ts";
import { Act, Answer, Icon, Question, lastShown, sendBulk, useRemote } from "./ui.tsx";

const AFTER_RUN: readonly BulkAction[] = ["stop", "restart", "select_server", "close"];

export type Ask = {
  action: "stop" | "close" | "select_server";
  members: readonly Member[];
  picks: Keys;
};

type Picking = {
  picked: readonly Member[];
  shown: number;
  onAll: () => void;
  onClear: () => void;
};

export function PickTools(props: Picking & { variant: "secondary" | "ghost" }) {
  let clear: HTMLElement | undefined;
  return (
    <>
      <Show when={props.picked.length < props.shown}>
        <Act variant={props.variant} offline onPress={() => props.onAll()} next={() => clear}>
          Select all
        </Act>
      </Show>
      <Act
        variant={props.variant}
        offline
        onPress={() => props.onClear()}
        ref={(element) => {
          clear = element;
        }}
      >
        Clear
      </Act>
    </>
  );
}

type OnSent = (picks: Keys, failed: Keys) => void;

type BarProps = Picking & {
  onRun: () => void;
  onAsk: (ask: Ask) => void;
  onSent: OnSent;
};

export function BulkBar(props: BarProps) {
  return (
    <Show when={props.picked.length > 0}>
      <Bar {...props} />
    </Show>
  );
}

function Bar(props: BarProps) {
  const remote = useRemote();
  const phone = usePhone();
  useShortcut("escape", () => props.onClear());
  const press = async (action: BulkAction) => {
    const picks = keysOf(props.picked);
    const members = props.picked.filter(({ row }) => canBulk(row, action));
    if (action === "stop" || action === "close" || action === "select_server")
      props.onAsk({ action, members, picks });
    else props.onSent(picks, await sendBulk(remote, { action }, members));
  };
  const Actions = (list: { of: readonly BulkAction[] }) => {
    const offered = createMemo(() =>
      list.of.filter((action) => props.picked.some(({ row }) => canBulk(row, action))),
    );
    return (
      <For each={offered()}>
        {(action) => (
          <Act variant="ghost" onPress={() => press(action)}>
            <Icon name={BULK[action].icon} />
            {action === "close" &&
            !props.picked.some(({ row }) => row.tabId !== null && canBulk(row, "close"))
              ? "Cancel launch"
              : BULK[action].label}
          </Act>
        )}
      </For>
    );
  };
  return (
    <div class="bulk-bar" role="group" aria-label="Selected accounts">
      <div class="bulk-head">
        <span class="bulk-count tnum" role="status">
          {props.picked.length} selected
        </span>
        <Show when={phone()}>
          <PickTools {...props} variant="ghost" />
        </Show>
      </div>
      <Actions of={["login"]} />
      <Show when={props.picked.some(eligible)}>
        <Act variant="ghost" onPress={() => props.onRun()} opensScripts>
          <Icon name="play" />
          Run…
        </Act>
      </Show>
      <Actions of={AFTER_RUN} />
    </div>
  );
}

export function BulkAsk(props: { ask: Ask | null; onClose: () => void; onSent: OnSent }) {
  const remote = useRemote();
  const asking = () => {
    const { ask } = props;
    return ask === null || ask.action === "select_server"
      ? null
      : { ...ask, action: ask.action, ...bulkQuestion(ask.action, ask.members) };
  };
  const confirm = async () => {
    const current = asking();
    if (current === null) return;
    const { action, members, picks } = current;
    props.onSent(picks, await sendBulk(remote, { action }, members));
  };
  const question = lastShown(asking);
  const moving = () => {
    const { ask } = props;
    if (ask?.action !== "select_server") return null;
    const asked = keysOf(ask.members);
    return remote.members().filter(({ key }) => asked.has(keyText(key)));
  };
  const movers = lastShown(moving);
  return (
    <>
      <Question
        open={asking() !== null}
        onOpenChange={(open) => {
          if (!open) props.onClose();
        }}
        title={question()?.title ?? ""}
        body={question()?.body ?? null}
      >
        <Answer variant="danger" onPress={confirm}>
          {question()?.confirm}
        </Answer>
      </Question>
      <ServerDialog
        open={moving() !== null}
        title={`Change server on ${count(movers()?.length ?? 0, "account", "accounts")}`}
        members={movers() ?? []}
        onClose={() => props.onClose()}
        onSent={(failed) => {
          if (props.ask !== null) props.onSent(props.ask.picks, failed);
        }}
      />
    </>
  );
}
