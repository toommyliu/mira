import type { AccountId, Fleet, RunEffect as AccountEffect } from "./api.ts";
import { count, names } from "./facts.ts";
import { type Member, type Scope, can, keyText } from "./fleet.ts";

export type RunEffect = AccountEffect | "queues";

export function runEffect({ row, account }: Member): RunEffect {
  if (account !== null) return account.runEffect;
  if (can(row, "run")) return row.tabId === null ? "opens" : "starts";
  return can(row, "replace") ? "stops" : "queues";
}

export const eligible = ({ row }: Member) =>
  can(row, "run") || can(row, "replace") || can(row, "enqueue");

const online = ({ row }: Member) => row.login === "online";

export const ready = (member: Member) => online(member) && runEffect(member) === "starts";

export type RowNote = { text: string; change: boolean };

export function rowNote(
  member: Member,
  picked: boolean,
  effect = runEffect(member),
): RowNote | null {
  const script = member.row.script?.name ?? null;
  const current = { text: member.row.statusLabel, change: false };
  switch (effect) {
    case "stays":
      return { text: "Already running", change: false };
    case "logsIn":
      return picked ? { text: "Logs in first", change: true } : current;
    case "clears":
      if (picked) return { text: "Clears its queue", change: true };
      return {
        text:
          member.row.queue.waiting.length > 0
            ? `${member.row.queue.waiting.length} queued`
            : (script ?? current.text),
        change: false,
      };
    case "starts":
      return ready(member) ? null : current;
    case "opens":
      return picked ? { text: "Opens first", change: true } : current;
    case "queues":
      return picked ? { text: "Can only queue", change: true } : current;
    case "stops":
      if (picked) return { text: `Stops ${script ?? "its script"}`, change: true };
      return script === null ? current : { text: script, change: false };
  }
}

export type Keys = ReadonlySet<string>;

export const keysOf = (members: readonly Member[]): Keys =>
  new Set(members.map(({ key }) => keyText(key)));

export type QuickPick = { key: string; label: string; members: Keys };

export function quickPicks(
  pool: readonly Member[],
  fleet: Fleet,
  scope: Scope,
): { states: QuickPick[]; setups: QuickPick[] } {
  const setups = scope.kind === "all" ? fleet.setups : [];
  const accounts = new Map<AccountId, string>();
  if (setups.length > 0) {
    for (const { key } of pool) {
      if (key.kind === "account") accounts.set(key.id, keyText(key));
    }
  }
  return {
    states: [
      { key: "ready", label: "Ready to run", members: keysOf(pool.filter(ready)) },
      { key: "online", label: "Online", members: keysOf(pool.filter(online)) },
    ],
    setups: setups
      .map(({ id, name, members }) => {
        const picked = new Set<string>();
        for (const member of members) {
          const key = accounts.get(member);
          if (key !== undefined) picked.add(key);
        }
        return { key: id, label: name, members: picked };
      })
      .filter(({ members }) => members.size > 0),
  };
}

export function firstPicks(pool: readonly Member[], shown: Keys | null): Keys {
  const free = (list: readonly Member[]) => {
    const now = list.filter(ready);
    return now.length > 0 ? now : list.filter((member) => runEffect(member) === "opens");
  };
  const seen = free(pool.filter(({ key }) => shown?.has(keyText(key))));
  return keysOf(seen.length > 0 ? seen : free(pool));
}

export const mark = (before: Keys, keys: readonly string[], on: boolean): Keys =>
  on ? new Set([...before, ...keys]) : new Set([...before].filter((each) => !keys.includes(each)));

export function tick(
  order: readonly string[],
  before: Keys,
  { key, on, from }: { key: string; on: boolean; from: string | null },
): Keys {
  const at = order.indexOf(key);
  const start = from === null ? -1 : order.indexOf(from);
  const reached = start === -1 ? [key] : order.slice(Math.min(start, at), Math.max(start, at) + 1);
  return mark(before, reached, on);
}

export function runSummary(targets: readonly Member[], effectOf = runEffect): string {
  const effects = targets.map(effectOf);
  const having = (effect: RunEffect) => effects.filter((each) => each === effect).length;
  const only = targets.length === 1;
  const clause = (effect: RunEffect, verb: string, one: string, unit: string) => {
    const n = having(effect);
    return n === 0 ? [] : [only ? one : `${verb} ${count(n, unit, unit + "s")}`];
  };
  const now = [
    ...clause("stops", "stops", "stops the current script", "script"),
    ...clause("clears", "clears", "clears its queue", "queue"),
  ];
  const before = [
    ...clause("opens", "opens", "opens the account", "account"),
    ...clause("logsIn", "logs in", "logs the account in", "account"),
  ];
  const actions = names([...now, ...before]);
  const lines = [];
  if (actions) {
    const subject = now.length
      ? `Running now ${actions}`
      : actions[0]?.toUpperCase() + actions.slice(1);
    lines.push(`${subject}${before.length ? " first" : ""}.`);
  }
  const stays = having("stays");
  if (stays > 0) {
    const subject = only ? targets[0]?.name : count(stays, "account", "accounts");
    lines.push(`${subject} ${stays === 1 ? "is" : "are"} already running this script.`);
  }
  return lines.join(" ");
}
