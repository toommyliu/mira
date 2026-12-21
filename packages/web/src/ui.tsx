import {
  AlertDialog,
  AlertDialogBackdrop,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
} from "@ui-sdk/solid/alert-dialog";
import { Button } from "@ui-sdk/solid/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import type { JSX } from "@solidjs/web";
import {
  type Accessor,
  For,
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
import type { Member } from "./fleet.ts";
import type { View } from "./route.ts";
import type { Link } from "./stream.ts";
import type { Loaded } from "./values.ts";

const PATHS = {
  alert: [
    "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3",
    "M12 9v4",
    "M12 17h.01",
  ],
  failed: ["M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20", "M12 8v4", "M12 16h.01"],
  check: ["M20 6 9 17l-5-5"],
  loader: ["M21 12a9 9 0 1 1-6.219-8.56"],
  back: ["m15 18-6-6 6-6"],
  up: ["m18 15-6-6-6 6"],
  down: ["m6 9 6 6 6-6"],
  close: ["M18 6 6 18", "m6 6 12 12"],
  plus: ["M5 12h14", "M12 5v14"],
  search: ["m21 21-4.34-4.34", "M11 3a8 8 0 1 0 0 16a8 8 0 1 0 0-16"],
  clock: ["M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20", "M12 6v6l4 2"],
  folder: [
    "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
  ],
  wifi: [
    "M12 20h.01",
    "M2 8.82a15 15 0 0 1 20 0",
    "M5 12.859a10 10 0 0 1 14 0",
    "M8.5 16.429a5 5 0 0 1 7 0",
  ],
  offline: [
    "M12 20h.01",
    "M8.5 16.429a5 5 0 0 1 7 0",
    "M5 12.859a10 10 0 0 1 5.17-2.69",
    "M19 12.859a10 10 0 0 0-2.007-1.523",
    "M2 8.82a15 15 0 0 1 4.177-2.643",
    "M22 8.82a15 15 0 0 0-11.288-3.764",
    "m2 2 20 20",
  ],
  skip: ["M5 4v16l10-8z", "M19 5v14"],
  trash: ["M3 6h18", "M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6", "M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"],
} as const;

export type IconName = keyof typeof PATHS;

export function Icon(props: { name: IconName; class?: string }) {
  return (
    <svg class={`icon ${props.class ?? ""}`} viewBox="0 0 24 24" aria-hidden="true">
      <For each={PATHS[props.name]}>{(d) => <path d={d} />}</For>
    </svg>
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
  class?: string;
  offline?: boolean;
}) {
  const remote = useRemote();
  const reason = () => (props.offline === true ? null : remote.blocked()) ?? props.reason ?? null;
  const tip = () => reason() ?? props.label ?? null;
  return (
    <Tooltip disabled={tip() === null}>
      <TooltipTrigger
        render={(trigger) => (
          <Button
            {...trigger}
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
