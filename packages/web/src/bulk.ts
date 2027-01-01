import type { Fleet, Row } from "./api.ts";
import type { Order } from "./commands.ts";
import { count, names } from "./facts.ts";
import { type Member, can, currentServerKey, serverKey, simpleOrder, tabTarget } from "./fleet.ts";
import type { IconName } from "./icons.ts";

export type BulkAction = "login" | "stop" | "restart" | "select_server" | "close";
export type Change =
  | { action: Exclude<BulkAction, "select_server"> }
  | { action: "select_server"; server: string };

export const BULK: Readonly<
  Record<BulkAction, { label: string; icon: IconName; failure: string }>
> = {
  login: { label: "Log in", icon: "login", failure: "log in to" },
  stop: { label: "Stop", icon: "stop", failure: "stop the script on" },
  restart: { label: "Restart", icon: "restart", failure: "restart the script on" },
  select_server: { label: "Server…", icon: "server", failure: "change server on" },
  close: { label: "Close", icon: "close", failure: "close" },
};

const LOGINS = ["login", "launch"] as const;

export const canBulk = (row: Row, action: BulkAction) =>
  action === "login" ? LOGINS.some((login) => can(row, login)) : can(row, action);

const NAMED = 3;

const who = (list: readonly Member[], many: string) =>
  list.length > NAMED ? many : names(list.map(({ name }) => name));

export function bulkOrder(change: Change, member: Member, fleet: Fleet): Order | null {
  if (change.action !== "select_server") {
    const wanted = change.action === "login" ? LOGINS : [change.action];
    const action = wanted.find((each) => can(member.row, each));
    return action === undefined ? null : simpleOrder(member, fleet, action);
  }
  const tab = tabTarget(member.row);
  return tab === null || currentServerKey(member) === serverKey(change.server)
    ? null
    : { type: "select_server", server: change.server, ...tab };
}

export function bulkFailure(action: BulkAction, failed: readonly Member[], error: string): string {
  return `Couldn't ${BULK[action].failure} ${who(failed, `${failed.length} accounts`)}. ${error}`;
}

const sentences = (...parts: readonly (string | null)[]) =>
  parts.filter((part) => part !== null).join(" ");

function gamesClose(games: number, scripts: number): string {
  const close = games === 1 ? "The game closes" : "The games close";
  if (scripts === 0) return `${close}.`;
  if (games === 1) return `${close} and its script stops.`;
  return `${close} and ${count(scripts, "script stops", "scripts stop")}.`;
}

export function bulkQuestion(
  action: "stop" | "close",
  list: readonly Member[],
): { title: string; body: string; confirm: string } {
  const one = list.length === 1 ? list[0] : undefined;
  const open = list.filter(({ row }) => row.tabId !== null);
  const unopened = list.length - open.length;
  const waiting = unopened === 0 ? null : `${count(unopened, "account", "accounts")} won't open.`;
  if (action === "stop") {
    const pauses = open.filter(
      ({ row }) => !row.queue.paused && row.queue.waiting.length > 0,
    ).length;
    const verb = open.length === 1 ? "stays" : "stay";
    const state = open.every(({ row }) => row.login === "online") ? "logged in" : "open";
    const pause = pauses === 1 && open.length === 1 ? " and its queue pauses" : "";
    return {
      title: one?.row.script?.name
        ? `Stop ${one.row.script.name} on ${one.name}?`
        : `Stop ${count(list.length, "script", "scripts")}?`,
      body: sentences(
        open.length === 0 ? null : `${who(open, "The accounts")} ${verb} ${state}${pause}.`,
        pauses > 0 && open.length > 1 ? `${count(pauses, "queue pauses", "queues pause")}.` : null,
        open.some(({ row }) => row.presence === "waitingToLogIn")
          ? "Pending logins are canceled."
          : null,
        waiting,
      ),
      confirm: one ? "Stop script" : "Stop scripts",
    };
  }
  if (open.length === 0) {
    return {
      title: one ? `Cancel launch for ${one.name}?` : `Cancel ${unopened} launches?`,
      body: one ? `${one.name} won't open.` : `${unopened} accounts won't open.`,
      confirm: one ? "Cancel launch" : "Cancel launches",
    };
  }
  const scripts = open.filter(({ row }) => can(row, "stop")).length;
  return {
    title: `Close ${who(list, `${list.length} accounts`)}?`,
    body: sentences(gamesClose(open.length, scripts), waiting),
    confirm: one ? "Close tab" : "Close accounts",
  };
}
