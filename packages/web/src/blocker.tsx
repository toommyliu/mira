import { Input } from "@ui-sdk/solid/input";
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
  type DialogId,
  type DialogRequest,
  type ScriptId,
  type TabId,
  inputs,
  servers,
} from "./api.ts";
import type { Answer, Values } from "./commands.ts";
import { statusTone } from "./facts.ts";
import {
  type Fix,
  type Member,
  type Repair,
  fixOf,
  runOrder,
  simpleOrder,
  tabTarget,
} from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { InputFields } from "./inputs.tsx";
import { Act, Icon, LoadProblem, Toned, createLoad, useRemote } from "./ui.tsx";
import { cleanValues, firstInvalid, missingForm } from "./values.ts";

export const REPAIR_LABEL: Record<Repair, string> = {
  launch: "Launch",
  login: "Log in",
  restart: "Restart",
};

const QUICK_CHOICES = 3;

function useReply(tabId: () => TabId, dialogId: () => DialogId) {
  const remote = useRemote();
  return (reply: Answer) =>
    remote.act({ type: "reply_dialog", tabId: tabId(), dialogId: dialogId(), reply });
}

function useFix(member: () => Member) {
  const remote = useRemote();
  const repair = (action: Repair) => {
    const order = simpleOrder(member(), remote.fleet(), action);
    return order === null ? undefined : remote.act(order);
  };
  const retry = (scriptId: ScriptId) => {
    const order = runOrder(member(), remote.fleet(), scriptId, { kind: "current" });
    return order === null ? undefined : remote.act(order);
  };
  return { repair, retry };
}

export function QuickFix(props: { member: Member }) {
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
  const { repair: runRepair, retry: runRetry } = useFix(() => props.member);
  return (
    <div class="needs-fix">
      <Switch>
        <Match when={reply()}>{(current) => <QuickReply fix={current()} onOpen={open} />}</Match>
        <Match when={repair()}>
          {(action) => <Act onPress={() => runRepair(action())}>{REPAIR_LABEL[action()]}</Act>}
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
            Choose server…
          </Act>
        </Match>
      </Switch>
    </div>
  );
}

function QuickReply(props: { fix: Extract<Fix, { kind: "reply" }>; onOpen: () => void }) {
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
            <Act variant="ghost" onPress={() => send({ kind: "cancel" })}>
              {confirm().cancel ?? "Cancel"}
            </Act>
            <Act onPress={() => send({ kind: "accept" })}>{confirm().confirm ?? "Confirm"}</Act>
          </>
        )}
      </Match>
      <Match when={chooseOf(request(), QUICK_CHOICES)}>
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
  const missing = () => {
    const current = fix();
    return current.kind === "inputs" ? current.scriptId : null;
  };
  const { repair: runRepair, retry: runRetry } = useFix(() => props.member);
  return (
    <Show when={blocker()}>
      {(current) => (
        <section
          class="blocker"
          data-tone={statusTone[props.member.row.status]}
          aria-labelledby="blocker-title"
          ref={recoverFocus()}
        >
          <h2 id="blocker-title" class="blocker-title">
            <Toned tone={statusTone[props.member.row.status]}>
              <Icon name={props.member.row.status === "failed" ? "failed" : "alert"} />
              {current().label}
            </Toned>
          </h2>
          <Switch>
            <Match when={reply()}>{(fix) => <Reply fix={fix()} />}</Match>
            <Match when={missing()} keyed>
              {(scriptId) => <MissingInputs member={props.member} scriptId={scriptId} />}
            </Match>
            <Match when={fix().kind === "server"}>
              <ServerPicker member={props.member} />
            </Match>
            <Match when={repair()}>
              {(action) => (
                <div class="blocker-actions">
                  <Act variant="primary" onPress={() => runRepair(action())}>
                    {REPAIR_LABEL[action()]}
                  </Act>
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
              <Act variant="ghost" onPress={() => send({ kind: "cancel" })}>
                {confirm().cancel ?? "Cancel"}
              </Act>
              <Act variant="primary" onPress={() => send({ kind: "accept" })}>
                {confirm().confirm ?? "Confirm"}
              </Act>
            </div>
          )}
        </Match>
        <Match when={promptOf(request())}>
          {(prompt) => <PromptReply prompt={prompt()} dialogId={props.fix.dialogId} send={send} />}
        </Match>
        <Match when={chooseOf(request())}>
          {(choose) => (
            <div class="choices" role="group" aria-labelledby="reply-message">
              <For each={choose().choices}>
                {(choice, index) => (
                  <Act class="choice" onPress={() => send({ kind: "pick", index: index() })}>
                    {choice}
                  </Act>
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
      <Act variant="ghost" onPress={() => props.send({ kind: "cancel" })}>
        Cancel
      </Act>
      <Act variant="primary" submit onPress={() => props.send({ kind: "accept", text: text() })}>
        Send
      </Act>
    </form>
  );
}

function MissingInputs(props: { member: Member; scriptId: ScriptId }) {
  const remote = useRemote();
  const load = createLoad(
    () => props.scriptId,
    (id) => inputs(remote.token, id),
  );
  const [values, setValues] = createSignal<Values>({});
  const form = createMemo(() => {
    const state = load.state();
    if (state?.kind !== "ok" || state.value.kind !== "typescript") return null;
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
    const order = runOrder(props.member, remote.fleet(), props.scriptId, {
      kind: "overrides",
      values: cleanValues(current.fields, values()),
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
              <span class="note">This run only. Saved inputs stay the same.</span>
              <Act variant="primary" onPress={run} reason={reason()}>
                Run with these inputs
              </Act>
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

export function ServerPicker(props: { member: Member; onPicked?: () => void }) {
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
  const here = () => props.member.row.place?.server ?? null;
  const list = () => {
    const state = load.state();
    return state?.kind === "ok" ? state.value : null;
  };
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
  const choose = async (server: string) => {
    const tab = tabTarget(props.member.row);
    if (tab === null) return;
    const sent = await remote.act({ type: "select_server", server, ...tab });
    if (sent.kind === "ok") props.onPicked?.();
  };
  return (
    <div class="servers-panel">
      <Show when={list() === null}>
        <LoadProblem state={load.state()} onRetry={load.retry} loading="Checking servers…" />
      </Show>
      <Show when={list()}>
        {(current) => (
          <>
            <Show when={checking()}>
              <p class="muted note">
                <Icon name="loader" class="spin" />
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
              when={current().servers.length > 0}
              fallback={<p class="empty">No servers found.</p>}
            >
              <ul class="servers">
                <For each={current().servers}>
                  {(server) => (
                    <li>
                      <Act
                        class="server"
                        onPress={() => choose(server.name)}
                        reason={
                          !server.online
                            ? "Offline"
                            : server.name === here()
                              ? "Already here"
                              : server.players >= server.capacity
                                ? "Full"
                                : null
                        }
                      >
                        <strong class="server-name">{server.name}</strong>
                        <Show when={server.members}>
                          <span class="tag">Members</span>
                        </Show>
                        <span class="server-count tnum">
                          {server.players.toLocaleString()}/{server.capacity.toLocaleString()}
                        </span>
                        <Show when={server.name === here()}>
                          <span class="muted">Current</span>
                        </Show>
                      </Act>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
