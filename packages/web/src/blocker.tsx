import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { Input } from "@ui-sdk/solid/input";
import { Listbox, ListboxItem, createListboxController } from "@ui-sdk/solid/listbox";
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";

import {
  type Blocker,
  type DialogId,
  type DialogRequest,
  type ScriptId,
  type Server,
  type TabId,
  inputs,
  servers,
} from "./api.ts";
import type { Answer, Values } from "./commands.ts";
import {
  type Fix,
  type Member,
  type Repair,
  can,
  currentServerKey,
  fixOf,
  runOrder,
  serverKey,
  simpleOrder,
  tabTarget,
} from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { InputFields } from "./inputs.tsx";
import { Scroller } from "./scroller.tsx";
import type { Keys } from "./targets.ts";
import {
  Act,
  Blocked,
  type Confirmation,
  ConfirmOrders,
  Icon,
  LoadProblem,
  createLoad,
  sendBulk,
  useRemote,
} from "./ui.tsx";
import { cleanValues, firstInvalid, missingForm } from "./values.ts";

export const REPAIR_LABEL: Record<Repair, string> = {
  launch: "Launch",
  login: "Log in",
  restart: "Restart",
  close: "Close tab",
};

function useReply(tabId: () => TabId, dialogId: () => DialogId) {
  const remote = useRemote();
  return (reply: Answer) =>
    remote.act({ type: "reply_dialog", tabId: tabId(), dialogId: dialogId(), reply });
}

export const closeQuestion = ({ name, row }: Member) => ({
  title: `Close ${name}?`,
  body: can(row, "stop") ? "The game closes and its script stops." : "The game closes.",
  confirm: "Close tab",
});

function RepairButton(props: { member: Member; action: Repair; variant: "primary" | "secondary" }) {
  const remote = useRemote();
  const [confirming, setConfirming] = createSignal<Confirmation | null>(null);
  const repair = () => {
    const fleet = remote.fleet();
    const order = simpleOrder(props.member, fleet, props.action);
    if (order === null) return;
    if (order.type !== "close") return remote.act(order);
    setConfirming({ instance: fleet.instance, orders: [order], ...closeQuestion(props.member) });
  };
  return (
    <>
      <Act variant={props.variant} onPress={repair}>
        {REPAIR_LABEL[props.action]}
      </Act>
      <Show when={props.action === "close"}>
        <ConfirmOrders confirmation={confirming()} onClose={() => setConfirming(null)} />
      </Show>
    </>
  );
}

function useRetry(member: () => Member) {
  const remote = useRemote();
  return (scriptId: ScriptId) => {
    const order = runOrder(member(), remote.fleet(), scriptId, { kind: "current" });
    return order === null ? undefined : remote.act(order);
  };
}

export function QuickFix(props: { member: Member; choices: number }) {
  const remote = useRemote();
  const fix = createMemo(() => fixOf(props.member.row));
  const reply = () => {
    const current = fix();
    return current.kind === "reply" ? current : null;
  };
  const repair = () => {
    const current = fix();
    return current.kind === "repair" ? current.action : null;
  };
  const retry = () => {
    const current = fix();
    return current.kind === "retry" ? current.scriptId : null;
  };
  const open = () => remote.go({ kind: "member", key: props.member.key });
  const runRetry = useRetry(() => props.member);
  return (
    <div class="quick-fix">
      <Switch>
        <Match when={reply()}>
          {(current) => <QuickReply fix={current()} choices={props.choices} onOpen={open} />}
        </Match>
        <Match when={repair()} keyed>
          {(action) => <RepairButton member={props.member} action={action} variant="secondary" />}
        </Match>
        <Match when={retry()}>
          {(scriptId) => <Act onPress={() => runRetry(scriptId())}>Run again</Act>}
        </Match>
        <Match when={fix().kind === "inputs"}>
          <Act offline onPress={open}>
            Set inputs…
          </Act>
        </Match>
        <Match when={fix().kind === "server"}>
          <Act offline onPress={open}>
            Choose…
          </Act>
        </Match>
      </Switch>
    </div>
  );
}

function QuickReply(props: {
  fix: Extract<Fix, { kind: "reply" }>;
  choices: number;
  onOpen: () => void;
}) {
  const send = useReply(
    () => props.fix.tabId,
    () => props.fix.dialogId,
  );
  const request = () => props.fix.request;
  return (
    <Switch>
      <Match when={request().op === "alert"}>
        <Act onPress={() => send({ kind: "accept" })}>Continue</Act>
      </Match>
      <Match when={confirmOf(request())}>
        {(confirm) => (
          <>
            <Act onPress={() => send({ kind: "cancel" })}>{confirm().cancel ?? "Cancel"}</Act>
            <Act onPress={() => send({ kind: "accept" })}>{confirm().confirm ?? "Confirm"}</Act>
          </>
        )}
      </Match>
      <Match when={chooseOf(request(), props.choices)}>
        {(choose) => (
          <For each={choose().choices}>
            {(choice, index) => (
              <Act onPress={() => send({ kind: "pick", index: index() })}>{choice}</Act>
            )}
          </For>
        )}
      </Match>
      <Match when={true}>
        <Act offline onPress={props.onOpen}>
          Answer…
        </Act>
      </Match>
    </Switch>
  );
}

function confirmOf(request: DialogRequest) {
  return request.op === "confirm" ? request : null;
}

function chooseOf(request: DialogRequest, limit = Number.POSITIVE_INFINITY) {
  return request.op === "choose" && request.choices.length <= limit ? request : null;
}

function promptOf(request: DialogRequest) {
  return request.op === "prompt" ? request : null;
}

export function BlockerCard(props: { member: Member }) {
  const blocker = () => props.member.row.blocker;
  const fix = createMemo(() => fixOf(props.member.row));
  const reply = () => {
    const current = fix();
    return current.kind === "reply" ? current : null;
  };
  const repair = () => {
    const current = fix();
    return current.kind === "repair" ? current.action : null;
  };
  const retry = () => {
    const current = fix();
    return current.kind === "retry" ? current.scriptId : null;
  };
  const missing = createMemo(
    () => {
      const current = fix();
      return current.kind === "inputs" ? current : null;
    },
    { equals: (a, b) => a?.scriptId === b?.scriptId && a?.jobId === b?.jobId },
  );
  const runRetry = useRetry(() => props.member);
  const heading = (current: Blocker) =>
    current.kind === "dialog"
      ? `${props.member.row.script?.name ?? "The script"} is waiting for you`
      : current.label;
  return (
    <Show when={blocker()}>
      {(current) => (
        <section class="blocker" aria-labelledby="blocker-title" ref={recoverFocus()}>
          <h2 id="blocker-title" class="blocker-title" data-tone="attention">
            {heading(current())}
          </h2>
          <Switch>
            <Match when={reply()}>{(fix) => <Reply fix={fix()} />}</Match>
            <Match when={missing()} keyed>
              {(request) => <MissingInputs member={props.member} request={request} />}
            </Match>
            <Match when={fix().kind === "server"}>
              <ServerPicker members={[props.member]} />
            </Match>
            <Match when={repair()} keyed>
              {(action) => (
                <div class="blocker-actions">
                  <RepairButton member={props.member} action={action} variant="primary" />
                </div>
              )}
            </Match>
            <Match when={retry()}>
              {(scriptId) => (
                <div class="blocker-actions">
                  <Act variant="primary" onPress={() => runRetry(scriptId())}>
                    Run again
                  </Act>
                </div>
              )}
            </Match>
          </Switch>
        </section>
      )}
    </Show>
  );
}

function Reply(props: { fix: Extract<Fix, { kind: "reply" }> }) {
  const send = useReply(
    () => props.fix.tabId,
    () => props.fix.dialogId,
  );
  const request = () => props.fix.request;
  return (
    <div class="reply">
      <Show when={request().title}>
        {(title) => <strong class="reply-title">{title()}</strong>}
      </Show>
      <p id="reply-message" class="reply-message">
        {request().message}
      </p>
      <Switch>
        <Match when={request().op === "alert"}>
          <div class="blocker-actions">
            <Act variant="primary" onPress={() => send({ kind: "accept" })}>
              Continue
            </Act>
          </div>
        </Match>
        <Match when={confirmOf(request())}>
          {(confirm) => (
            <div class="blocker-actions" role="group" aria-labelledby="reply-message">
              <Act variant="primary" onPress={() => send({ kind: "accept" })}>
                {confirm().confirm ?? "Confirm"}
              </Act>
              <Act variant="ghost" onPress={() => send({ kind: "cancel" })}>
                {confirm().cancel ?? "Cancel"}
              </Act>
            </div>
          )}
        </Match>
        <Match when={promptOf(request())}>
          {(prompt) => <PromptReply prompt={prompt()} dialogId={props.fix.dialogId} send={send} />}
        </Match>
        <Match when={chooseOf(request())}>
          {(choose) => (
            <div class="blocker-actions reply-choices" role="group" aria-labelledby="reply-message">
              <For each={choose().choices}>
                {(choice, index) => (
                  <Act onPress={() => send({ kind: "pick", index: index() })}>{choice}</Act>
                )}
              </For>
              <Act variant="ghost" onPress={() => send({ kind: "cancel" })}>
                Cancel
              </Act>
            </div>
          )}
        </Match>
      </Switch>
    </div>
  );
}

function PromptReply(props: {
  prompt: Extract<DialogRequest, { op: "prompt" }>;
  dialogId: DialogId;
  send: (reply: Answer) => Promise<unknown>;
}) {
  const [text, setText] = createSignal("");
  createEffect(
    () => props.dialogId,
    () => {
      setText(props.prompt.default ?? "");
    },
  );
  return (
    <form class="blocker-form" ref={recoverFocus()} onSubmit={(event) => event.preventDefault()}>
      <Input
        class="input"
        aria-labelledby="reply-message"
        value={text()}
        placeholder={props.prompt.placeholder ?? ""}
        onValueChange={(value) => setText(value)}
      />
      <Act variant="primary" submit onPress={() => props.send({ kind: "accept", text: text() })}>
        Send
      </Act>
      <Act variant="ghost" onPress={() => props.send({ kind: "cancel" })}>
        Cancel
      </Act>
    </form>
  );
}

function MissingInputs(props: { member: Member; request: Extract<Fix, { kind: "inputs" }> }) {
  const remote = useRemote();
  const { scriptId, jobId } = props.request;
  const load = createLoad(
    () => scriptId,
    (id, signal) => inputs(remote.token, id, signal),
  );
  const [values, setValues] = createSignal<Values>({});
  const form = createMemo(() => {
    const state = load.state();
    if (state?.kind !== "ok") return null;
    return missingForm(state.value.fields, state.value.current, state.value.defaults);
  });
  createEffect(form, (current) => {
    if (current !== null) setValues(current.start);
  });
  const reason = () => {
    const current = form();
    return current === null ? "Loading inputs" : firstInvalid(current.fields, values());
  };
  const run = () => {
    const current = form();
    if (current === null) return undefined;
    const edited = cleanValues(current.fields, values());
    if (jobId !== undefined) {
      const tab = tabTarget(props.member.row);
      if (tab === null) return undefined;
      return remote.act({ type: "answer_inputs", ...tab, jobId, scriptId, values: edited });
    }
    const order = runOrder(props.member, remote.fleet(), scriptId, {
      kind: "overrides",
      values: edited,
    });
    return order === null ? undefined : remote.act(order);
  };
  return (
    <div class="blocker-inputs" ref={recoverFocus()}>
      <LoadProblem state={load.state()} onRetry={load.retry} loading="Loading inputs…" />
      <Show when={form()}>
        {(current) => (
          <>
            <InputFields
              fields={current().shown}
              values={values()}
              onChange={(key, value) => setValues((all) => ({ ...all, [key]: value }))}
            />
            <div class="blocker-actions">
              <Act variant="primary" onPress={run} reason={reason()}>
                Run with these inputs
              </Act>
              <span class="note">This run only. Saved inputs stay the same.</span>
            </div>
          </>
        )}
      </Show>
    </div>
  );
}

const SERVER_POLL_MS = 1_500;
const SERVER_POLLS = 8;
const SERVER_RECHECK_MS = 5_000;

function population({ online, players, capacity }: Server): string {
  if (!online) return "Offline";
  return players >= capacity ? "Full" : players.toLocaleString();
}

function signal(pingMs: number | null): 0 | 1 | 2 | 3 {
  if (pingMs === null) return 0;
  if (pingMs < 100) return 3;
  return pingMs < 200 ? 2 : 1;
}

export function ServerPicker(props: {
  members: readonly Member[];
  onSent?: (failed: Keys) => void;
}) {
  const remote = useRemote();
  const load = createLoad(
    () => true,
    () => servers(remote.token),
  );
  const [polls, setPolls] = createSignal(0);
  let readyAt = 0;
  createEffect(load.state, (state) => {
    if (state?.kind !== "ok") return;
    readyAt =
      state.value.ready || state.value.ageMs === null
        ? 0
        : performance.now() + Math.max(0, SERVER_RECHECK_MS - state.value.ageMs);
    if (state.value.status !== "running" || polls() >= SERVER_POLLS) return;
    const timer = setTimeout(() => {
      setPolls((count) => count + 1);
      load.retry();
    }, SERVER_POLL_MS);
    return () => clearTimeout(timer);
  });
  const counts = createMemo(() => {
    const counts = new Map<string, number>();
    for (const member of props.members) {
      const key = currentServerKey(member);
      if (key !== null) counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return counts;
  });
  const on = (server: string) => counts().get(serverKey(server)) ?? 0;
  const list = () => {
    const state = load.state();
    return state?.kind === "ok" ? state.value : null;
  };
  const current = createMemo(() =>
    props.members.length === 0
      ? null
      : (list()?.servers.find(({ name }) => on(name) === props.members.length)?.name ?? null),
  );
  const [rechecking, setRechecking] = createSignal(false);
  let recheck: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(recheck));
  const checking = () => rechecking() || (list()?.status === "running" && polls() < SERVER_POLLS);
  const stalled = () => !rechecking() && list()?.status === "running" && polls() >= SERVER_POLLS;
  const failed = () => !rechecking() && list()?.status === "failed";
  const checkAgain = () => {
    const wait = Math.max(0, readyAt - performance.now());
    setPolls(0);
    setRechecking(true);
    clearTimeout(recheck);
    recheck = setTimeout(() => {
      setRechecking(false);
      load.retry();
    }, wait);
  };
  const [sending, setSending] = createSignal<string | null>(null);
  let shown = true;
  onCleanup(() => {
    shown = false;
  });
  const choose = async (server: string) => {
    if (sending() !== null) return;
    setSending(server);
    const failed = await sendBulk(remote, { action: "select_server", server }, props.members);
    setSending(null);
    if (shown) props.onSent?.(failed);
  };
  const options = createListboxController<string>();
  let panel: HTMLElement | undefined;
  createEffect(
    () => list() !== null,
    (loaded) => {
      const popup = panel?.closest('[role="dialog"]') ?? null;
      // The listbox ignores focus() until its own mount effects have run.
      if (loaded && popup !== null && popup === document.activeElement) {
        queueMicrotask(() => options.focus());
      }
    },
  );
  return (
    <div
      class="servers-panel"
      ref={(element) => {
        panel = element;
      }}
    >
      <Show when={list() === null}>
        <LoadProblem state={load.state()} onRetry={load.retry} loading="Checking servers…" />
      </Show>
      <Show when={list()}>
        {(loaded) => (
          <>
            <Show when={checking()}>
              <p class="muted note">
                <Icon name="spinner" />
                Checking servers…
              </p>
            </Show>
            <Show when={failed() || stalled()}>
              <div class="blocker-actions">
                <p class="note" data-tone={stalled() ? undefined : "danger"}>
                  {stalled()
                    ? "Servers are slow to answer. These counts may be old."
                    : "Couldn't check servers. These counts may be old."}
                </p>
                <Act variant="ghost" onPress={checkAgain}>
                  Check again
                </Act>
              </div>
            </Show>
            <Show
              when={loaded().servers.length > 0}
              fallback={<p class="empty">No servers found.</p>}
            >
              <Listbox
                class="servers"
                controller={options}
                activation="manual"
                aria-label="Servers"
                value={current()}
                onValueChange={(server) => {
                  if (server !== null) void choose(server);
                }}
              >
                <For each={loaded().servers} keyed={(server: Server) => server.name}>
                  {(server) => (
                    <ListboxItem
                      class="btn server"
                      data-variant="ghost"
                      data-pending={sending() === server().name ? "" : undefined}
                      value={server().name}
                      label={server().name}
                      disabled={
                        remote.blocked() !== null || !server().online || server().name === current()
                      }
                    >
                      <strong class="server-name">{server().name}</strong>
                      <Show when={server().members}>
                        <span class="server-note members">Members</span>
                      </Show>
                      <Show when={on(server().name) > 0}>
                        <span class="server-note">
                          {server().name === current() ? "Current" : `${on(server().name)} here`}
                        </span>
                      </Show>
                      <span class="server-count tnum">{population(server())}</span>
                      <span class="server-ping tnum">
                        {server().pingMs === null ? null : `${server().pingMs} ms`}
                      </span>
                      <span class="signal" data-level={signal(server().pingMs)} aria-hidden="true">
                        <i />
                        <i />
                        <i />
                      </span>
                    </ListboxItem>
                  )}
                </For>
              </Listbox>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

export function ServerDialog(props: {
  open: boolean;
  title: string;
  members: readonly Member[];
  onClose: () => void;
  onSent?: (failed: Keys) => void;
}) {
  return (
    <Dialog
      open={props.open}
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
      presentation="auto"
    >
      <DialogBackdrop class="backdrop" />
      <DialogContent class="dialog narrow">
        <div class="dialog-head">
          <DialogTitle class="dialog-title">{props.title}</DialogTitle>
        </div>
        <Scroller class="dialog-scroll">
          <Blocked class="note" />
          <ServerPicker
            members={props.members}
            onSent={(failed) => {
              props.onSent?.(failed);
              if (failed.size < props.members.length) props.onClose();
            }}
          />
        </Scroller>
        <DialogClose class="btn icon dialog-close" data-variant="ghost" aria-label="Close">
          <Icon name="close" />
        </DialogClose>
      </DialogContent>
    </Dialog>
  );
}
