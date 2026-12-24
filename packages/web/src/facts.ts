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

const PLURAL: Record<Day, string> = {
  Mon: "Mondays",
  Tue: "Tuesdays",
  Wed: "Wednesdays",
  Thu: "Thursdays",
  Fri: "Fridays",
  Sat: "Saturdays",
  Sun: "Sundays",
};

function daysText(days: readonly Day[]): string {
  const on = DAYS.filter((day) => days.includes(day));
  const first = on[0];
  const last = on.at(-1);
  if (first === undefined || last === undefined) return "";
  if (on.length === 1) return PLURAL[first];
  const list = on.join(", ");
  if (list === "Sat, Sun") return "Weekends";
  if (list === "Mon, Tue, Wed, Thu, Fri") return "Weekdays";
  if (on.length === 7) return "Daily";
  if (on.length > 2 && DAYS.indexOf(last) - DAYS.indexOf(first) === on.length - 1) {
    return `${first} to ${last}`;
  }
  if (on.length === 6) return `Daily except ${DAYS.find((day) => !on.includes(day))}`;
  return list;
}

export const HOUR_CYCLE = new Intl.DateTimeFormat([], { hour: "numeric" }).resolvedOptions().hour12
  ? 12
  : 24;

function timeOfDay(at: string): string {
  const [hours = 0, minutes = 0] = at.split(":").map(Number);
  return new Date(2000, 0, 1, hours, minutes).toLocaleTimeString([], {
    hour: "numeric",
    minute: "2-digit",
  });
}

export const scheduleText = (trigger: Trigger) =>
  `${daysText(trigger.days)} at ${timeOfDay(trigger.at)}`;

export function defaultStart(refresh: string): string {
  const [hours = 0, minutes = 0] = refresh.split(":").map(Number);
  const start = hours * 60 + minutes + 5;
  const digits = (value: number) => String(value).padStart(2, "0");
  return `${digits(Math.floor(start / 60) % 24)}:${digits(start % 60)}`;
}

export function knownZone(name: string | null): string | undefined {
  if (name === null) return undefined;
  try {
    return new Intl.DateTimeFormat([], { timeZone: name }).resolvedOptions().timeZone;
  } catch {
    return undefined;
  }
}

function zoneName(at: number, timeZone: string | undefined, locale?: string): string {
  const parts = new Intl.DateTimeFormat(locale, { timeZone, timeZoneName: "short" });
  return parts.formatToParts(at).find(({ type }) => type === "timeZoneName")?.value ?? "";
}

export const refreshTime = (refresh: string, now: number, timeZone: string | undefined) =>
  `${timeOfDay(refresh)} ${zoneName(now, timeZone)}`;

export const serverMidnight = (now: number) =>
  `${timeOfDay("00:00")} server time (${zoneName(now, "America/New_York", "en-US")})`;

function daysAhead(at: Date, now: number, timeZone: string | undefined): number {
  const date = new Intl.DateTimeFormat("en-CA", { timeZone });
  return (Date.parse(date.format(at)) - Date.parse(date.format(now))) / 86_400_000;
}

function runDay(iso: string, now: number, timeZone: string | undefined): string {
  const at = new Date(iso);
  const ahead = daysAhead(at, now, timeZone);
  if (ahead === 0) return "today";
  if (ahead === 1) return "tomorrow";
  return at.toLocaleDateString(
    [],
    ahead > 0 && ahead < 7
      ? { weekday: "long", timeZone }
      : { month: "short", day: "numeric", timeZone },
  );
}

export function nextRun(
  planned: Planned,
  now: number,
  timeZone: string | undefined,
): { text: string; tone: Tone } | null {
  const next = planned.next;
  if (next === null) return null;
  switch (next.kind) {
    case "at":
      return { text: `Next run ${runDay(next.at, now, timeZone)}`, tone: "muted" };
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

function runMoment(iso: string, now: number, timeZone: string | undefined): string {
  const at = new Date(iso);
  const time = at.toLocaleTimeString([], { hour: "numeric", minute: "2-digit", timeZone });
  const day =
    daysAhead(at, now, timeZone) === 0
      ? "today"
      : at.toLocaleDateString([], {
          weekday: "short",
          month: "short",
          day: "numeric",
          timeZone,
        });
  return `${day} at ${time}`;
}

export function lastRun(
  planned: Planned,
  now: number,
  timeZone: string | undefined,
): { text: string; tone: Tone } | null {
  const last = planned.last;
  if (last === null) return null;
  return {
    text: `Last run: ${RESULT[last.result]} ${runMoment(last.at, now, timeZone)}`,
    tone: last.result === "started" ? "muted" : "danger",
  };
}
