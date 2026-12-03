import type { Row, Setup, StartMode } from "./api.ts";

export type Tone = "neutral" | "good" | "warning" | "danger";

export function elapsed(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

export function login(row: Row): string {
  switch (row.login) {
    case "loading":
      return row.percent === undefined ? "Loading" : `Loading ${row.percent}%`;
    case "loggingIn":
      return row.attempt === undefined
        ? "Logging in"
        : `Logging in, try ${row.attempt[0]} of ${row.attempt[1]}`;
    case "retrying":
      return row.attempt === undefined
        ? "Retrying login"
        : `Retrying login, ${row.attempt[0]} of ${row.attempt[1]}`;
    case "chooseServer":
      return "Choosing a server";
    case "online":
      return "Online";
    case "reconnecting":
      return "Reconnecting";
    case "disconnected":
      return "Disconnected";
    case "failed":
      return "Login failed";
    case "broken":
      return "Game stopped";
  }
}

export function script(row: Row, now: number): string | null {
  const script = row.script;
  if (script === undefined) return null;
  const running = (verb: string) =>
    script.since === undefined ? verb : `${verb} ${elapsed(now - script.since)}`;
  switch (script.phase) {
    case "queued":
      return `${script.name} · queued`;
    case "running":
      return `${script.name} · ${running("running")}`;
    case "needsInput":
      return `${script.name} · needs input`;
    case "stopping":
      return `${script.name} · stopping`;
    case "finished":
      return `${script.name} · finished`;
    case "stopped":
      return `${script.name} · stopped`;
    case "failed":
      return `${script.name} · failed`;
  }
}

export function queue(row: Row): string | null {
  if (row.queue === undefined) return null;
  const queued = `${row.queue.waiting} queued`;
  return row.queue.paused === true ? `${queued}, paused` : queued;
}

export function tone(row: Row): Tone {
  if (row.login === "failed" || row.login === "broken" || row.login === "disconnected") {
    return "danger";
  }
  if (row.script?.phase === "failed") return "danger";
  if (row.script?.phase === "needsInput" || row.login === "reconnecting") return "warning";
  if (row.login === "retrying" || row.login === "chooseServer") return "warning";
  if (row.login === "online" && row.script?.phase === "running") return "good";
  return "neutral";
}

export function place(row: Row): string | null {
  if (row.area === undefined) return null;
  return row.cell === undefined ? row.area : `${row.area} · ${row.cell}`;
}

export function character(row: Row): string | null {
  const parts = [row.class, row.level === undefined ? undefined : `level ${row.level}`];
  const known = parts.filter((part) => part !== undefined);
  return known.length === 0 ? null : known.join(" · ");
}

export function clock(at: number): string {
  return new Date(at).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

export function startLabel(setup: Setup): { verb: string; mode: StartMode } | null {
  if (setup.script === undefined) return null;
  if (setup.members > 0 && setup.done >= setup.members)
    return { verb: "Start again", mode: "fresh" };
  if (setup.done > 0) return { verb: "Continue", mode: "continue" };
  return { verb: "Start", mode: "continue" };
}

export function progress(setup: Setup): string {
  const parts = [
    setup.script ?? "No script",
    `${setup.running} of ${setup.members} running`,
    setup.done > 0 ? `${setup.done} done` : null,
  ];
  return parts.filter((part) => part !== null).join(" · ");
}

export function names(list: readonly string[]): string {
  if (list.length <= 1) return list.join("");
  return `${list.slice(0, -1).join(", ")} and ${list[list.length - 1]}`;
}
