import type { Day, Display, Planned, Row, RunResult, Status, TabFact, Trigger } from "./api.ts";

export type Tone = "default" | "muted" | "attention" | "danger";

export const statusTone: Record<Status, Tone> = {
  notOpen: "muted",
  starting: "default",
  running: "default",
  idle: "muted",
  needsYou: "attention",
  failed: "danger",
  done: "muted",
};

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
  if (row.login !== "online" || script === null || script.since === null) return null;
  const elapsed = now - script.since;
  switch (script.phase) {
    case "starting":
    case "running":
      return span(elapsed);
    case "finished":
    case "exited":
    case "stopped":
    case "failed":
    case "killed":
      return ago(elapsed);
    default:
      return null;
  }
}

export type Shown = { fact: TabFact; text: string; tone: Tone };
export type ShownLine = { start: readonly Shown[]; end: Shown | null };
export type TabRow = { name: readonly Shown[]; lines: readonly ShownLine[] };

export function fact(row: Row, which: TabFact, now: number): Shown | null {
  const shown = (text: string | null | undefined, tone: Tone): Shown | null =>
    text === null || text === undefined || text === "" ? null : { fact: which, text, tone };
  switch (which) {
    case "status":
      return shown(row.statusLabel, statusTone[row.status]);
    case "script":
      return shown(row.login === "online" ? row.script?.name : null, "default");
    case "time":
      return shown(scriptTime(row, now), "muted");
    case "server":
      return shown(row.place?.server, "muted");
    case "queue": {
      const waiting = row.queue.waiting.length;
      return shown(waiting > 0 ? `${waiting} queued` : null, "muted");
    }
    case "activity":
      return shown(row.script?.activity, "default");
  }
}

export function sidebarDisplay(display: Display, open: readonly Row[]): Display {
  if (display.tabHeight !== "same" || open.some((row) => row.script?.activity)) return display;
  return {
    ...display,
    tabRows: display.tabRows.map(([which, at]) => [which, which === "activity" ? "hidden" : at]),
  };
}

export function tabRow(display: Display, row: Row, now: number): TabRow {
  const on = (line: "name" | "second" | "third") =>
    display.tabRows.filter(([, at]) => at === line).map(([which]) => which);
  const lines = (["second", "third"] as const)
    .map(on)
    .filter((facts) => facts.length > 0)
    .map((facts): ShownLine => {
      const endAt = facts.length > 1 ? facts.length - 1 : -1;
      const start = facts.flatMap((which, at) =>
        at === endAt ? [] : (fact(row, which, now) ?? []),
      );
      const last = facts[endAt];
      return { start, end: last === undefined ? null : fact(row, last, now) };
    })
    .filter((line) => display.tabHeight === "same" || line.start.length > 0 || line.end !== null);
  return { name: on("name").flatMap((which) => fact(row, which, now) ?? []), lines };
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
