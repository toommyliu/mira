import {
  AlertDialog,
  AlertDialogBackdrop,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@ui-sdk/solid/alert-dialog";
import { Button } from "@ui-sdk/solid/button";
import {
  Command,
  CommandEmpty,
  CommandInput,
  CommandItem,
  CommandList,
} from "@ui-sdk/solid/command";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
  DialogTrigger,
} from "@ui-sdk/solid/dialog";
import { For, Show, createMemo, createSignal, onCleanup } from "solid-js";

import {
  type Action,
  type Row,
  type Script,
  type Sent,
  type Setup,
  type SetupOrder,
  type SetupSent,
  command,
  scripts,
  setupCommand,
} from "./api.ts";
import { canStart, canStop, names } from "./format.ts";

const DOTNET_UNAVAILABLE = ".NET is unavailable. Check Mira on your Mac and retry while online.";

function report(sent: Sent, action: Action): string | null {
  switch (sent) {
    case "sent":
      return action === "login" ? "Login queued." : null;
    case "signedOut":
      return null;
    case "gone":
      return "This tab closed.";
    case "notNow":
      return "Mira can't do that on this tab right now.";
    case "stale":
      return "The tab changed before Mira got that. Check it and try again.";
    case "script":
      return "That script changed since this list loaded. Choose it again.";
    case "dotnet":
      return DOTNET_UNAVAILABLE;
    case "broken":
      return "That script has an error, so it can't start. Open it in Mira's Scripts window to see it.";
    case "inputs":
      return "That script needs inputs. Set them in Mira's Scripts window first.";
    case "failed":
      return "Mira didn't answer. Try again.";
  }
}

type Send = (action: Action, revision: number, script?: string) => Promise<Sent>;

const NOTE_MS = 8000;

export function Controls(props: { row: Row; token: string; onSignedOut: (token: string) => void }) {
  const [note, setNote] = createSignal<{ text: string; tab: string } | null>(null);
  let fade: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(fade));
  const has = (action: Action) => props.row.actions?.includes(action) === true;
  const send: Send = async (action, revision, script) => {
    const token = props.token;
    const sent = await command(token, props.row.id, action, revision, script);
    if (sent === "signedOut") props.onSignedOut(token);
    return sent;
  };
  const done = (sent: Sent, action: Action) => {
    const text = report(sent, action);
    clearTimeout(fade);
    setNote(text === null ? null : { text, tab: props.row.id });
    fade = setTimeout(() => setNote(null), NOTE_MS);
  };
  const shown = () => {
    const current = note();
    return current !== null && current.tab === props.row.id ? current.text : "";
  };
  return (
    <section class="controls" aria-label="Controls">
      <Show when={(props.row.actions?.length ?? 0) > 0}>
        <div class="actions">
          <Show when={has("run")}>
            <Picker
              action="run"
              label="Run script…"
              title={`Run a script on ${props.row.title}`}
              row={props.row}
              token={props.token}
              send={send}
              onDone={done}
              onSignedOut={props.onSignedOut}
            />
          </Show>
          <Show when={has("replace")}>
            <Picker
              action="replace"
              label="Replace…"
              title={`Replace ${props.row.script?.name ?? "the script"}`}
              description="It stops, the queue pauses, and the script you choose starts."
              row={props.row}
              token={props.token}
              send={send}
              onDone={done}
              onSignedOut={props.onSignedOut}
            />
          </Show>
          <Show when={has("stop")}>
            <Stop row={props.row} send={send} onDone={done} />
          </Show>
          <Show when={has("login")}>
            <Button onClick={async () => done(await send("login", props.row.revision), "login")}>
              Log in
            </Button>
          </Show>
        </div>
      </Show>
      <p class="note" role="status">
        {shown()}
      </p>
    </section>
  );
}

function Stop(props: { row: Row; send: Send; onDone: (sent: Sent, action: Action) => void }) {
  let seen = props.row.revision;
  return (
    <AlertDialog
      onOpenChange={(open) => {
        if (open) seen = props.row.revision;
      }}
    >
      <AlertDialogTrigger>Stop</AlertDialogTrigger>
      <AlertDialogBackdrop />
      <AlertDialogContent class="confirm">
        <AlertDialogTitle>Stop {props.row.script?.name ?? "the script"}?</AlertDialogTitle>
        <AlertDialogDescription>
          It stops on {props.row.title}, and the tab's queue pauses.
        </AlertDialogDescription>
        <div class="dialog-actions">
          <AlertDialogClose>Cancel</AlertDialogClose>
          <AlertDialogClose
            value="confirm"
            class="danger"
            action={async () => props.onDone(await props.send("stop", seen), "stop")}
          >
            Stop
          </AlertDialogClose>
        </div>
      </AlertDialogContent>
    </AlertDialog>
  );
}

type Catalog =
  | { kind: "loading" }
  | { kind: "listed"; scripts: readonly Script[] }
  | { kind: "failed" };

const STATUS = { loading: "loading", listed: "idle", failed: "error" } as const;

function where(script: Script): string | null {
  const parts = [script.source, script.folder].filter((part) => part !== undefined);
  return parts.length === 0 ? null : parts.join(" / ");
}

function Picker(props: {
  action: "run" | "replace";
  label: string;
  title: string;
  description?: string;
  row: Row;
  token: string;
  send: Send;
  onDone: (sent: Sent, action: Action) => void;
  onSignedOut: (token: string) => void;
}) {
  const [open, setOpen] = createSignal(false);
  const [catalog, setCatalog] = createSignal<Catalog>({ kind: "loading" });
  const [problem, setProblem] = createSignal("");
  let seen = props.row.revision;
  const load = async () => {
    setCatalog({ kind: "loading" });
    const token = props.token;
    const listed = await scripts(token);
    if (listed.kind === "signedOut") return props.onSignedOut(token);
    setCatalog(listed);
  };
  const choose = async (id: string) => {
    setProblem("");
    const sent = await props.send(props.action, seen, id);
    if (sent === "broken" || sent === "inputs" || sent === "dotnet" || sent === "failed") {
      setProblem(report(sent, props.action) ?? "");
      return;
    }
    if (sent === "script") {
      setProblem(report(sent, props.action) ?? "");
      await load();
      return;
    }
    setOpen(false);
    props.onDone(sent, props.action);
  };
  const listed = () => {
    const current = catalog();
    return current.kind === "listed" ? current.scripts : [];
  };
  return (
    <Dialog
      open={open()}
      presentation="auto"
      onOpenChange={(next) => {
        if (next) {
          seen = props.row.revision;
          setProblem("");
          void load();
        }
        setOpen(next);
      }}
    >
      <DialogTrigger>{props.label}</DialogTrigger>
      <DialogBackdrop />
      <DialogContent class="picker">
        <DialogTitle>{props.title}</DialogTitle>
        <Show when={props.description}>
          {(description) => <DialogDescription>{description()}</DialogDescription>}
        </Show>
        <Command status={STATUS[catalog().kind]} onAction={(id) => choose(id)}>
          <CommandInput aria-label="Search scripts" placeholder="Search scripts" />
          <CommandEmpty>
            {catalog().kind === "loading"
              ? "Loading scripts…"
              : catalog().kind === "failed"
                ? "Mira didn't send its scripts. Close this and try again."
                : "No scripts match."}
          </CommandEmpty>
          <CommandList class="scripts">
            <For each={listed()} keyed={(script: Script) => script.id}>
              {(script) => (
                <CommandItem
                  value={script().id}
                  label={script().name}
                  keywords={[script().folder, script().source].filter(
                    (word): word is string => word !== undefined,
                  )}
                  class="script"
                >
                  <span class="script-name">{script().name}</span>
                  <Show when={where(script())}>
                    {(place) => <span class="script-where">{place()}</span>}
                  </Show>
                </CommandItem>
              )}
            </For>
          </CommandList>
        </Command>
        <p class="note" role="status">
          {problem()}
        </p>
        <div class="dialog-actions">
          <DialogClose>Cancel</DialogClose>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function setupReport(sent: SetupSent): string {
  switch (sent.kind) {
    case "sent":
    case "signedOut":
    case "conflicts":
      return "";
    case "gone":
      return "This setup was renamed or deleted.";
    case "script":
      return "This setup has no scripts. Add one in Mira's Manager.";
    case "members":
      return "This setup has no accounts. Add some in Mira's Manager.";
    case "dotnet":
      return DOTNET_UNAVAILABLE;
    case "broken":
      return "A script in this setup has an error, so the setup can't start. Open the script in Mira's Scripts window to see the error.";
    case "inputs":
      return "This setup's script inputs aren't ready. Set or recover them in Mira's Scripts window.";
    case "window":
      return "Mira couldn't open a game window for some accounts.";
    case "players":
      return "Every player in this setup stopped. Reopen the affected tabs in Mira and try again.";
    case "accounts":
      return "Mira couldn't read its saved setups.";
    case "failed":
      return "Mira didn't answer. Try again.";
  }
}

export function SetupControls(props: {
  setup: Setup;
  token: string;
  onSignedOut: (token: string) => void;
}) {
  const id = createMemo(() => props.setup.id);
  const [note, setNote] = createSignal("");
  const [conflicts, setConflicts] = createSignal<{
    names: readonly string[];
    confirm: string;
  } | null>(() => {
    id();
    return null;
  });
  let fade: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(fade));
  const send = async (order: SetupOrder) => {
    const token = props.token;
    const setup = props.setup;
    const sent = await setupCommand(token, setup, order);
    if (sent.kind === "signedOut") props.onSignedOut(token);
    if (id() !== setup.id) return;
    setConflicts(sent.kind === "conflicts" ? { names: sent.names, confirm: sent.confirm } : null);
    clearTimeout(fade);
    setNote(setupReport(sent));
    fade = setTimeout(() => setNote(""), NOTE_MS);
  };
  const busy = () => conflicts()?.names ?? [];
  const replace = async () => {
    const current = conflicts();
    if (current === null) return;
    await send({ action: "start", conflicts: "replace", confirm: current.confirm });
  };
  return (
    <div class="setup-controls">
      <div class="actions">
        <Show when={canStart(props.setup)}>
          <Button onClick={() => send({ action: "start" })}>Start</Button>
          <Button onClick={() => send({ action: "start", conflicts: "enqueue" })}>
            Add to queue
          </Button>
        </Show>
        <Show when={canStop(props.setup)}>
          <AlertDialog>
            <AlertDialogTrigger>Stop</AlertDialogTrigger>
            <AlertDialogBackdrop />
            <AlertDialogContent class="confirm">
              <AlertDialogTitle>Stop {props.setup.name}?</AlertDialogTitle>
              <AlertDialogDescription>
                This stops running and queued scripts on this setup's accounts. The accounts stay
                logged in.
              </AlertDialogDescription>
              <div class="dialog-actions">
                <AlertDialogClose>Cancel</AlertDialogClose>
                <AlertDialogClose
                  value="confirm"
                  class="danger"
                  action={() => send({ action: "stop" })}
                >
                  Stop
                </AlertDialogClose>
              </div>
            </AlertDialogContent>
          </AlertDialog>
        </Show>
      </div>
      <AlertDialog
        open={conflicts() !== null}
        onOpenChange={(open, details) => {
          if (details.reason === "action") details.cancel();
          else if (!open) setConflicts(null);
        }}
      >
        <AlertDialogBackdrop />
        <AlertDialogContent class="confirm">
          <AlertDialogTitle>Start {props.setup.name}?</AlertDialogTitle>
          <AlertDialogDescription>
            {busy().length === 1
              ? `${names(busy())} already has a script running or waiting. Replacing stops active scripts and clears waiting queues.`
              : `${names(busy())} already have scripts running or waiting. Replacing stops active scripts and clears waiting queues.`}
          </AlertDialogDescription>
          <div class="dialog-actions">
            <AlertDialogClose>Cancel</AlertDialogClose>
            <AlertDialogClose action={() => send({ action: "start", conflicts: "skip" })}>
              Skip busy
            </AlertDialogClose>
            <AlertDialogClose action={() => send({ action: "start", conflicts: "enqueue" })}>
              Add to queue
            </AlertDialogClose>
            <AlertDialogClose value="confirm" class="primary" action={replace}>
              Replace
            </AlertDialogClose>
          </div>
        </AlertDialogContent>
      </AlertDialog>
      <p class="note" role="status">
        {note()}
      </p>
    </div>
  );
}
