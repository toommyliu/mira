import {
  AlertDialog,
  AlertDialogBackdrop,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  type AlertDialogProps,
  AlertDialogTitle,
} from "@ui-sdk/solid/alert-dialog";
import { Button } from "@ui-sdk/solid/button";
import {
  Tooltip,
  TooltipContent,
  type TooltipOpenChangeReason,
  TooltipShortcut,
  TooltipTrigger,
  createTooltipController,
} from "@ui-sdk/solid/tooltip";
import type { JSX } from "@solidjs/web";
import {
  type Accessor,
  Show,
  createContext,
  createEffect,
  createSignal,
  onCleanup,
  untrack,
  useContext,
} from "solid-js";

import {
  type Fetched,
  type Fleet,
  type Instance,
  type Row,
  type Token,
  UNREACHABLE,
} from "./api.ts";
import type { Captured, Order, Sent } from "./commands.ts";
import { type Tone, statusTone } from "./facts.ts";
import { recoverFocus } from "./focus.ts";
import type { Member, MemberKey } from "./fleet.ts";
import { ICONS, type IconName } from "./icons.ts";
import type { View } from "./route.ts";
import { Scroller } from "./scroller.tsx";
import { type Link, reconnecting } from "./stream.ts";
import type { Loaded } from "./values.ts";

export function Icon(props: { name: IconName; class?: string }) {
  return (
    <span
      class={`icon ${props.name === "spinner" ? "spinner" : ""} ${props.class ?? ""}`}
      aria-hidden="true"
      innerHTML={ICONS[props.name]}
    />
  );
}

export function StatusDot(props: { row: Row }) {
  return (
    <Show when={props.row.status === "needsYou"}>
      <span class="dot" aria-hidden="true" />
    </Show>
  );
}

export function StatusWord(props: { row: Row }) {
  return (
    <span class="status" data-tone={statusTone(props.row)}>
      <StatusDot row={props.row} />
      <span>{props.row.statusLabel}</span>
    </span>
  );
}

export function Toned(props: { tone: Tone; children: JSX.Element; class?: string }) {
  return (
    <span class={props.class} data-tone={props.tone}>
      {props.children}
    </span>
  );
}

export interface Remote {
  readonly token: Token;
  readonly link: Accessor<Link>;
  readonly fleet: Accessor<Fleet>;
  readonly unredacted: Accessor<Fleet>;
  readonly redacting: Accessor<boolean>;
  readonly members: Accessor<readonly Member[]>;
  readonly now: Accessor<number>;
  readonly blocked: Accessor<string | null>;
  readonly send: (order: Order, instance?: Instance) => Promise<Sent>;
  readonly act: (order: Order, instance?: Instance) => Promise<Sent>;
  readonly report: (sent: Sent) => void;
  readonly fail: (problem: string) => void;
  readonly go: (view: View) => void;
  readonly path: (view: View) => string;
  readonly memberKey: (key: MemberKey) => string;
  readonly signOut: () => void;
}

export const RemoteContext = createContext<Remote>();
export const useRemote = () => useContext(RemoteContext);

export const PaneStatusContext = createContext<() => JSX.Element>(() => null);

export function PaneTop(props: { children: JSX.Element }) {
  const status = useContext(PaneStatusContext);
  let top: HTMLDivElement;
  const resized = new ResizeObserver(() => {
    top.closest<HTMLElement>(".pane")?.style.setProperty("--pane-top", `${top.offsetHeight}px`);
  });
  onCleanup(() => resized.disconnect());
  return (
    <div
      class="pane-top"
      ref={(element) => {
        top = element;
        resized.observe(element);
      }}
    >
      {props.children}
      {status()}
    </div>
  );
}

export type Confirmation = Captured & {
  readonly title: string;
  readonly body: string | null;
  readonly confirm: string;
};

export const flag = (on: boolean) => (on ? "true" : "false");

export function createHoverTip() {
  const controller = createTooltipController();
  const [cause, setCause] = createSignal<TooltipOpenChangeReason | null>(null);
  return {
    controller,
    changed: (reason: TooltipOpenChangeReason) => setCause(reason),
    leave: () => {
      if (cause() === "trigger-hover") controller.close();
    },
    pressed: () => (cause() === "trigger-press" ? "" : undefined),
  };
}

export type Variant = "primary" | "secondary" | "outline" | "ghost" | "danger";

export function Act(props: {
  children: JSX.Element;
  onPress: () => unknown;
  variant?: Variant;
  disabled?: boolean;
  reason?: string | null;
  label?: string;
  tip?: string;
  shortcut?: string;
  class?: string;
  offline?: boolean;
  submit?: boolean;
  describedBy?: string;
  ref?: (element: HTMLElement) => void;
  next?: () => HTMLElement | null | undefined;
}) {
  const remote = useRemote();
  const reason = () => props.reason ?? null;
  const disabled = () =>
    props.disabled === true ||
    reason() !== null ||
    (props.offline !== true && remote.blocked() !== null);
  const tip = () => reason() ?? props.tip ?? props.label ?? null;
  const recover = recoverFocus(() => props.next?.());
  const hover = createHoverTip();
  return (
    <Tooltip
      controller={hover.controller}
      onOpenChange={(_, details) => hover.changed(details.reason)}
      disabled={tip() === null && (disabled() || props.shortcut === undefined)}
      shortcut={props.shortcut ?? ""}
      type="description"
    >
      <TooltipTrigger
        onPointerLeave={hover.leave}
        render={(trigger) => (
          <Button
            {...trigger}
            ref={[trigger.ref, recover, props.ref]}
            type={props.submit === true ? "submit" : "button"}
            aria-describedby={reason() === null ? props.describedBy : trigger["aria-describedby"]}
            class={`btn ${props.class ?? ""}`}
            data-variant={props.variant ?? "secondary"}
            aria-label={props.label}
            disabled={disabled()}
            focusableWhenDisabled
            onClick={(event: MouseEvent) => {
              const dismiss: unknown = trigger.onClick;
              if (typeof dismiss === "function") dismiss(event);
              return disabled() ? undefined : props.onPress();
            }}
          />
        )}
      >
        {props.children}
      </TooltipTrigger>
      <TooltipContent class="tip" side="top" data-pressed={hover.pressed()}>
        {tip()}
        <Show when={props.shortcut}>
          <TooltipShortcut class="tip-keys" />
        </Show>
      </TooltipContent>
    </Tooltip>
  );
}

export function Blocked(props: { class: string }) {
  const remote = useRemote();
  return (
    <Show when={remote.blocked()}>
      {(reason) => (
        <p class={props.class} data-tone="attention" role="status">
          {reason()}
        </p>
      )}
    </Show>
  );
}

export function Question(props: {
  open: boolean;
  onOpenChange: NonNullable<AlertDialogProps["onOpenChange"]>;
  title: string;
  body: string | null;
  children: JSX.Element;
  class?: string;
  ref?: (element: HTMLElement) => void;
}) {
  return (
    <AlertDialog
      open={props.open}
      onOpenChange={(open, details) => props.onOpenChange(open, details)}
    >
      <AlertDialogBackdrop class="backdrop" />
      <AlertDialogContent class={`dialog ${props.class ?? "narrow"}`} ref={props.ref}>
        <AlertDialogTitle class="dialog-title">{props.title}</AlertDialogTitle>
        <Show when={props.body}>
          {(body) => (
            <Scroller>
              <AlertDialogDescription class="dialog-body">{body()}</AlertDialogDescription>
            </Scroller>
          )}
        </Show>
        <Blocked class="dialog-body" />
        <div class="dialog-foot">
          <AlertDialogClose class="btn" data-variant="ghost">
            Cancel
          </AlertDialogClose>
          {props.children}
        </div>
      </AlertDialogContent>
    </AlertDialog>
  );
}

export function Answer(props: {
  children: JSX.Element;
  onPress: () => Promise<unknown>;
  variant: Variant;
}) {
  const remote = useRemote();
  return (
    <AlertDialogClose
      class="btn"
      data-variant={props.variant}
      disabled={remote.blocked() !== null}
      action={() => props.onPress()}
    >
      {props.children}
    </AlertDialogClose>
  );
}

export function ConfirmOrders(props: { confirmation: Confirmation | null; onClose: () => void }) {
  const remote = useRemote();
  const confirm = async () => {
    const current = props.confirmation;
    if (current === null) return;
    await Promise.all(current.orders.map((order) => remote.act(order, current.instance)));
  };
  return (
    <Question
      open={props.confirmation !== null}
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
      title={props.confirmation?.title ?? ""}
      body={props.confirmation?.body ?? null}
    >
      <Answer variant="danger" onPress={confirm}>
        {props.confirmation?.confirm}
      </Answer>
    </Question>
  );
}

export function problem(sent: Sent): string | null {
  switch (sent.kind) {
    case "ok":
    case "signedOut":
      return null;
    case "refused":
      return sent.error;
    case "offline":
      return sent.reason;
    case "unreachable":
      return UNREACHABLE;
  }
}

export function createLoad<K, T>(
  key: () => K | null,
  load: (key: K, signal: AbortSignal) => Promise<Fetched<T>>,
) {
  const remote = useRemote();
  const [attempt, setAttempt] = createSignal(0);
  const [state, setState] = createSignal<Loaded<T> | null>(null);
  const retry = () => setAttempt((n) => n + 1);
  createEffect(
    () => ({ key: key(), attempt: attempt() }),
    ({ key }) => {
      if (key === null) {
        setState(null);
        return;
      }
      const dropped = new AbortController();
      const started = untrack(remote.link);
      setState({ kind: "loading" });
      void load(key, dropped.signal).then((result) => {
        if (dropped.signal.aborted) return;
        if (result.kind === "signedOut") remote.signOut();
        const link = remote.link();
        if (result.kind === "unreachable" && link.kind === "live" && link !== started) retry();
        else setState(result);
      });
      return () => dropped.abort();
    },
  );
  createEffect(
    () => remote.link().kind === "live",
    (live) => {
      if (live && untrack(state)?.kind === "unreachable") retry();
    },
  );
  return { state, retry };
}

export function LoadProblem(props: {
  state: Loaded<unknown> | null;
  onRetry: () => void;
  loading: string;
}) {
  const remote = useRemote();
  const waiting = () => {
    if (props.state?.kind === "loading") return props.loading;
    return props.state?.kind === "unreachable" && reconnecting(remote.link())
      ? "Waiting for Mira to reconnect…"
      : null;
  };
  return (
    <Show when={props.state !== null && props.state.kind !== "ok" ? props.state : null}>
      {(state) => (
        <div class="load-note" role="status">
          <Show
            when={waiting()}
            fallback={
              <>
                <span class="error">{loadError(state())}</span>
                <Act variant="ghost" offline onPress={props.onRetry}>
                  Try again
                </Act>
              </>
            }
          >
            {(text) => (
              <span class="muted">
                <Icon name="spinner" />
                {text()}
              </span>
            )}
          </Show>
        </div>
      )}
    </Show>
  );
}

function loadError(state: Loaded<unknown>): string {
  switch (state.kind) {
    case "refused":
      return state.error;
    case "unreachable":
      return "Couldn't reach Mira";
    case "loading":
    case "ok":
    case "signedOut":
      return "";
  }
}
