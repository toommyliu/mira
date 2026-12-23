import {
  AlertDialog,
  AlertDialogBackdrop,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
} from "@ui-sdk/solid/alert-dialog";
import { Button } from "@ui-sdk/solid/button";
import { Tooltip, TooltipContent, TooltipShortcut, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import type { JSX } from "@solidjs/web";
import {
  type Accessor,
  Show,
  createContext,
  createEffect,
  createSignal,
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
import type { Member } from "./fleet.ts";
import { ICONS, type IconName } from "./icons.ts";
import type { View } from "./route.ts";
import type { Link } from "./stream.ts";
import type { Loaded } from "./values.ts";

export function Icon(props: { name: IconName; class?: string }) {
  return (
    <span class={`icon ${props.class ?? ""}`} aria-hidden="true" innerHTML={ICONS[props.name]} />
  );
}

const STATUS_ICON: Partial<Record<Row["status"], IconName>> = {
  starting: "loader",
  needsYou: "alert",
  failed: "failed",
  done: "check",
};

export function StatusWord(props: { row: Row }) {
  const icon = () => STATUS_ICON[props.row.status];
  return (
    <span class="status" data-tone={statusTone[props.row.status]}>
      <Show when={icon()}>
        {(name) => <Icon name={name()} class={name() === "loader" ? "spin" : ""} />}
      </Show>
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
  readonly members: Accessor<readonly Member[]>;
  readonly now: Accessor<number>;
  readonly blocked: Accessor<string | null>;
  readonly send: (order: Order, instance?: Instance) => Promise<Sent>;
  readonly act: (order: Order, instance?: Instance) => Promise<Sent>;
  readonly report: (sent: Sent) => void;
  readonly go: (view: View) => void;
  readonly signOut: () => void;
}

export const RemoteContext = createContext<Remote>();
export const useRemote = () => useContext(RemoteContext);

export type Confirmation = Captured & {
  readonly title: string;
  readonly body: string | null;
  readonly confirm: string;
};

export const flag = (on: boolean) => (on ? "true" : "false");

export type Variant = "primary" | "secondary" | "ghost" | "danger";

export function Act(props: {
  children: JSX.Element;
  onPress: () => unknown;
  variant?: Variant;
  reason?: string | null;
  label?: string;
  shortcut?: string;
  class?: string;
  offline?: boolean;
  submit?: boolean;
  describedBy?: string;
  next?: () => HTMLElement | null | undefined;
}) {
  const remote = useRemote();
  const reason = () => (props.offline === true ? null : remote.blocked()) ?? props.reason ?? null;
  const tip = () => reason() ?? props.label ?? null;
  const recover = recoverFocus(() => props.next?.());
  return (
    <Tooltip
      disabled={tip() === null}
      shortcut={props.shortcut ?? ""}
      type={reason() === null && props.label !== undefined ? "label" : "description"}
    >
      <TooltipTrigger
        render={(trigger) => (
          <Button
            {...trigger}
            ref={[trigger.ref, recover]}
            type={props.submit === true ? "submit" : "button"}
            aria-describedby={reason() === null ? props.describedBy : trigger["aria-describedby"]}
            class={`btn ${props.class ?? ""}`}
            data-variant={props.variant ?? "secondary"}
            aria-label={props.label}
            disabled={reason() !== null}
            focusableWhenDisabled
            onClick={(event: MouseEvent) => {
              const dismiss: unknown = trigger.onClick;
              if (typeof dismiss === "function") dismiss(event);
              return reason() === null ? props.onPress() : undefined;
            }}
          />
        )}
      >
        {props.children}
      </TooltipTrigger>
      <TooltipContent class="tip" side="top">
        {tip()}
        <Show when={props.shortcut}>
          <TooltipShortcut class="tip-keys" />
        </Show>
      </TooltipContent>
    </Tooltip>
  );
}

export function Confirm(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  body?: string | null;
  confirm: string;
  onConfirm: () => Promise<unknown>;
  danger?: boolean;
  alternate?: { label: string; onPress: () => Promise<unknown> };
}) {
  const remote = useRemote();
  return (
    <AlertDialog open={props.open} onOpenChange={(open) => props.onOpenChange(open)}>
      <AlertDialogBackdrop class="backdrop" />
      <AlertDialogContent class="dialog narrow">
        <AlertDialogTitle class="dialog-title">{props.title}</AlertDialogTitle>
        <Show when={props.body}>
          {(body) => <AlertDialogDescription class="dialog-body">{body()}</AlertDialogDescription>}
        </Show>
        <Show when={remote.blocked()}>
          {(reason) => (
            <p class="dialog-body" data-tone="attention" role="status">
              {reason()}
            </p>
          )}
        </Show>
        <div class="dialog-foot">
          <AlertDialogClose class="btn" data-variant="ghost">
            Cancel
          </AlertDialogClose>
          <Show when={props.alternate}>
            {(alternate) => (
              <AlertDialogClose
                class="btn"
                data-variant="secondary"
                value="alternate"
                disabled={remote.blocked() !== null}
                action={() => alternate().onPress()}
              >
                {alternate().label}
              </AlertDialogClose>
            )}
          </Show>
          <AlertDialogClose
            class="btn"
            data-variant={props.danger === false ? "primary" : "danger"}
            value="confirm"
            disabled={remote.blocked() !== null}
            action={() => props.onConfirm()}
          >
            {props.confirm}
          </AlertDialogClose>
        </div>
      </AlertDialogContent>
    </AlertDialog>
  );
}

export function ConfirmOrders(props: { confirmation: Confirmation | null; onClose: () => void }) {
  const remote = useRemote();
  return (
    <Confirm
      open={props.confirmation !== null}
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
      title={props.confirmation?.title ?? ""}
      body={props.confirmation?.body ?? null}
      confirm={props.confirmation?.confirm ?? ""}
      onConfirm={async () => {
        const current = props.confirmation;
        if (current === null) return;
        await Promise.all(current.orders.map((order) => remote.act(order, current.instance)));
      }}
    />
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

export function createLoad<K, T>(key: () => K | null, load: (key: K) => Promise<Fetched<T>>) {
  const remote = useRemote();
  const [attempt, setAttempt] = createSignal(0);
  const [state, setState] = createSignal<Loaded<T> | null>(null);
  createEffect(
    () => ({ key: key(), attempt: attempt() }),
    ({ key }) => {
      if (key === null) {
        setState(null);
        return;
      }
      let live = true;
      setState({ kind: "loading" });
      void load(key).then((result) => {
        if (!live) return;
        if (result.kind === "signedOut") remote.signOut();
        setState(result);
      });
      return () => {
        live = false;
      };
    },
  );
  return { state, retry: () => setAttempt((n) => n + 1) };
}

export function LoadProblem(props: {
  state: Loaded<unknown> | null;
  onRetry: () => void;
  loading: string;
}) {
  return (
    <Show when={props.state !== null && props.state.kind !== "ok" ? props.state : null}>
      {(state) => (
        <div class="load-note" role="status">
          <Show
            when={state().kind !== "loading"}
            fallback={
              <span class="muted">
                <Icon name="loader" class="spin" />
                {props.loading}
              </span>
            }
          >
            <span class="error">{loadError(state())}</span>
            <Act variant="ghost" offline onPress={props.onRetry}>
              Try again
            </Act>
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
      return UNREACHABLE;
    case "loading":
    case "ok":
    case "signedOut":
      return "";
  }
}
