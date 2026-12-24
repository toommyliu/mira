import type { Day, Planned, Row, RunResult, Trigger } from "./api.ts";

export type Tone = "default" | "muted" | "attention" | "danger";

export const statusTone = (row: Row): Tone => (row.status === "needsYou" ? "attention" : "muted");

export function span(ms: number): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes === 0) return "<1m";
  if (minutes < 60) return `${minutes}m`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

export function ago(ms: number): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes === 0) return "just now";
  if (minutes < 60) return `${minutes}m ago`;
  return `${Math.floor(minutes / 60)}h ago`;
}

export const clock = (at: number) =>
  new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });

export const exactClock = (at: number) =>
  new Date(at).toLocaleTimeString([], {
    hour: "numeric",
    minute: "numeric",
    second: "numeric",
    fractionalSecondDigits: 3,
  });

export function scriptTime(row: Row, now: number): string | null {
  const script = row.script;
  if (script === null || script.since === null) return null;
  if (row.login !== "online" && row.login !== "loggedOut") return null;
  const elapsed = now - script.since;
  switch (script.phase) {
    case "running":
      return span(elapsed);
    case "finished":
    case "stopped":
    case "failed":
      return ago(elapsed);
    default:
      return null;
  }
}

export function sidebarLabel(row: Row, now: number): string {
  const timed = row.login === "online" || row.script?.phase === "running";
  const time = timed && row.status !== "needsYou" ? scriptTime(row, now) : null;
  return time === null ? row.statusLabel : `${row.statusLabel} ${time}`;
}

export const blockerText = ({ blocker }: Row) =>
  blocker?.kind === "dialog" ? blocker.request.message : (blocker?.label ?? null);

function ended(script: NonNullable<Row["script"]>, now: number): string {
  const text = `${script.name} ${script.phase}`;
  return script.since === null ? text : `${text} ${ago(now - script.since)}`;
}

export function sidebarLine(
  row: Row,
  now: number,
): { script: string | null; detail: string | null } {
  if (row.presence === "closed") {
    return { script: null, detail: row.script === null ? null : ended(row.script, now) };
  }
  const detail = row.status === "needsYou" ? blockerText(row) : (row.script?.activity ?? null);
  return { script: row.script?.name ?? (detail === null ? "No script" : null), detail };
}

export function place(row: Row): string | null {
  const place = row.place;
  if (place === null) return null;
  const parts = [place.server, place.area, place.cell].filter(
    (part) => part !== null && part !== "",
  );
  return parts.length === 0 ? null : parts.join(" · ");
}

export function character(row: Row): string | null {
  const known = row.character;
  if (known === null) return null;
  const parts = [known.class, known.level === null ? null : `level ${known.level}`].filter(
    (part) => part !== null && part !== "",
  );
  return parts.length === 0 ? null : parts.join(" · ");
}

export function names(list: readonly string[]): string {
  if (list.length <= 1) return list.join("");
  return `${list.slice(0, -1).join(", ")} and ${list.at(-1)}`;
}

export const needYou = (n: number) => `${n} ${n === 1 ? "needs" : "need"} you`;

export const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

export const DAYS: readonly Day[] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

function daysText(days: readonly Day[]): string {
  if (DAYS.every((day) => days.includes(day))) return "Every day";
  return DAYS.filter((day) => days.includes(day)).join(", ");
}

function timeOfDay(at: string): string {
  const [hours = 0, minutes = 0] = at.split(":").map(Number);
  return new Date(2000, 0, 1, hours, minutes).toLocaleTimeString([], {
    hour: "numeric",
    minute: "2-digit",
  });
}

export function scheduleText(trigger: Trigger): string {
  const when = trigger.kind === "daily" ? `at ${timeOfDay(trigger.at)}` : "at daily reset";
  return `${daysText(trigger.days)} ${when}`;
}

function moment(iso: string, now: number): string {
  const at = new Date(iso);
  const today = new Date(now);
  const time = at.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (at.toDateString() === today.toDateString()) return `today at ${time}`;
  const tomorrow = new Date(now + 86_400_000);
  if (at.toDateString() === tomorrow.toDateString()) return `tomorrow at ${time}`;
  return `${at.toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" })} at ${time}`;
}

export function nextRun(planned: Planned, now: number): { text: string; tone: Tone } | null {
  const next = planned.next;
  if (next === null) return null;
  switch (next.kind) {
    case "at":
      return { text: `Next ${moment(next.at, now)}`, tone: "muted" };
    case "paused":
      return { text: "Paused", tone: "attention" };
    case "overdue":
      return { text: "Overdue", tone: "attention" };
  }
}

const RESULT: Record<RunResult, string> = {
  started: "Started",
  noSetup: "Setup not found",
  accountsUnreadable: "Accounts unreadable",
  noScript: "No script",
  noMembers: "No accounts",
  scriptBroken: "Script broken",
  dotnetUnavailable: ".NET unavailable",
  needsInputs: "Needs inputs",
  inputsUnreadable: "Inputs unreadable",
  unavailable: "Unavailable",
};

export function lastRun(planned: Planned, now: number): { text: string; tone: Tone } | null {
  const last = planned.last;
  if (last === null) return null;
  return {
    text: `Last run: ${RESULT[last.result]} ${moment(last.at, now)}`,
    tone: last.result === "started" ? "muted" : "danger",
  };
}
