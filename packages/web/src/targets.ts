import type { Fleet } from "./api.ts";
import { count } from "./facts.ts";
import { type Member, type Scope, can, inScope, keyText } from "./fleet.ts";

export type RunEffect = "starts" | "opens" | "stops" | "queues";

export function runEffect({ row }: Member): RunEffect {
  if (can(row, "run")) return row.tabId === null ? "opens" : "starts";
  return can(row, "replace") ? "stops" : "queues";
}

export const eligible = ({ row }: Member) =>
  can(row, "run") || can(row, "replace") || can(row, "enqueue");

const online = ({ row }: Member) => row.login === "online";

export const ready = (member: Member) => online(member) && runEffect(member) === "starts";

export type RowNote = { text: string; change: boolean };

export function rowNote(member: Member, picked: boolean): RowNote | null {
  const script = member.row.script?.name ?? null;
  const current = { text: member.row.statusLabel, change: false };
  switch (runEffect(member)) {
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
  return {
    states: [
      { key: "ready", label: "Ready to run", members: keysOf(pool.filter(ready)) },
      { key: "online", label: "Online", members: keysOf(pool.filter(online)) },
    ],
    setups: setups
      .map(({ id, name }) => ({
        key: id,
        label: name,
        members: keysOf(inScope(pool, fleet, { kind: "setup", id })),
      }))
      .filter(({ members }) => members.size > 0),
  };
}

export function sweep(order: readonly string[], before: Keys, from: string, to: string): Keys {
  const ends = [order.indexOf(from), order.indexOf(to)];
  if (ends.includes(-1)) return before;
  const swept = order.slice(Math.min(...ends), Math.max(...ends) + 1);
  return before.has(from)
    ? new Set([...before].filter((key) => !swept.includes(key)))
    : new Set([...before, ...swept]);
}

export function runSummary(targets: readonly Member[]): string {
  const having = (effect: RunEffect) =>
    targets.filter((member) => runEffect(member) === effect).length;
  const only = targets.length === 1;
  const stops = having("stops");
  const opens = having("opens");
  const stopped = only ? "the current script" : count(stops, "script", "scripts");
  const opened = `${only ? "the account" : count(opens, "account", "accounts")} first`;
  if (stops === 0) return opens === 0 ? "" : `Opens ${opened}.`;
  return `Running now stops ${stopped}${opens === 0 ? "" : ` and opens ${opened}`}.`;
}
