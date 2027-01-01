import type { LogEvent, LogLine, TabId } from "./api.ts";
import { exactClock } from "./facts.ts";
import { hasWords } from "./words.ts";

export const KEEP_LINES = 500;

export type LogItem = { kind: "line"; line: LogLine } | { kind: "gap"; key: string };

export type Log = { tab: TabId | null; items: readonly LogItem[]; closed: boolean };

export const emptyLog = (tab: TabId | null): Log => ({ tab, items: [], closed: false });

export function applyLog(log: Log, event: LogEvent): Log {
  if (event.tabId !== log.tab) return log;
  if ("closed" in event) return { ...log, closed: true };
  const items = event.reset === undefined ? [...log.items] : [];
  const repeat = event.repeat;
  if (repeat !== undefined) {
    const at = items.findLastIndex((item) => item.kind === "line" && item.line.id === repeat.id);
    const item = items[at];
    if (item?.kind === "line") items[at] = { kind: "line", line: { ...item.line, ...repeat } };
  }
  const last = items.at(-1);
  if (event.gap === true && last?.kind === "line") {
    items.push({ kind: "gap", key: `gap-${last.line.id}` });
  }
  for (const line of event.lines ?? []) items.push({ kind: "line", line });
  return {
    tab: log.tab,
    items: items.length > KEEP_LINES ? items.slice(-KEEP_LINES) : items,
    closed: false,
  };
}

export function searchLog(items: readonly LogItem[], query: string): readonly LogItem[] {
  if (query.trim() === "") return items;
  return items.filter(
    (item) => item.kind === "line" && hasWords([item.line.text, item.line.detail ?? null], query),
  );
}

export const TRIMMED = "Older lines were trimmed.";

const LEVEL_TAG = { debug: "DEBUG ", info: "", warn: "WARN ", error: "ERROR " } as const;

export function logText(items: readonly LogItem[]): string {
  return items
    .map((item) => {
      if (item.kind === "gap") return TRIMMED;
      const { at, level, text, repeats = 1, detail } = item.line;
      const times = repeats > 1 ? ` (×${repeats})` : "";
      const more = detail === undefined ? "" : `\n${detail}`;
      return `${exactClock(at)} ${LEVEL_TAG[level]}${text}${times}${more}`;
    })
    .join("\n");
}

type Viewport = Pick<HTMLElement, "scrollHeight" | "scrollTop" | "clientHeight">;

export function createLogScroll() {
  let paused: TabId | null | undefined;
  return {
    resume() {
      paused = undefined;
    },
    onScroll(tab: TabId | null, target: Viewport) {
      const remaining = target.scrollHeight - target.scrollTop - target.clientHeight;
      paused = remaining < 24 ? undefined : tab;
    },
    follow({ tab, closed }: Log, target: Viewport) {
      if (paused !== undefined && (paused === tab || closed)) return;
      paused = undefined;
      target.scrollTop = target.scrollHeight;
    },
  };
}
