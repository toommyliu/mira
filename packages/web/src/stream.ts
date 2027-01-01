import {
  API,
  MiraTime,
  decodeBeat,
  decodeChanges,
  decodeFleet,
  decodeHello,
  decodeLog,
  decodeServers,
  post,
  type Fleet,
  type Instance,
  type LogEvent,
  type Posted,
  type Servers,
  type StreamId,
  type TabId,
  type Token,
} from "./api.ts";
import { applyChanges } from "./fleet.ts";

export const PAUSE_AFTER_MS = 10_000;
export const ANSWER_MS = 15_000;
export const SILENCE_MS = 15_000;
export const FOLLOW_TIMEOUT_MS = 10_000;
const RETRY_MS = [1_000, 2_000, 4_000, 8_000, 15_000] as const;

type Live = {
  kind: "live";
  streamId: StreamId;
  instance: Instance;
  time: () => MiraTime;
  lost: AbortSignal;
};
export type ServerDirectory = Servers & { stream: Live };

export type Link =
  | { kind: "connecting" }
  | Live
  | { kind: "retrying" }
  | { kind: "paused" }
  | { kind: "outdated" }
  | { kind: "signedOut" };

export const reconnecting = ({ kind }: Link) =>
  kind === "connecting" || kind === "retrying" || kind === "paused";

export interface Listener {
  readonly link: (link: Link) => void;
  readonly fleet: (fleet: Fleet) => void;
  readonly servers: (servers: ServerDirectory) => void;
  readonly log: (event: LogEvent) => void;
}

export interface Page {
  readonly hidden: () => boolean;
  readonly onChange: (listener: () => void) => () => void;
  readonly onOnline: (listener: () => void) => () => void;
}

export interface Stream {
  readonly follow: (tab: TabId | null) => void;
  readonly reconnect: () => Promise<void>;
  readonly close: () => void;
}

type End = "lost" | "signedOut" | "outdated";
type Timer = ReturnType<typeof setTimeout>;

async function logHeaders(page: string): Promise<Record<string, string>> {
  try {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(page));
    const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0"));
    return { "Mira-Log": hex.join("") };
  } catch {
    return {};
  }
}

const transient = (sent: Posted) =>
  sent.kind === "unreachable" ||
  (sent.kind === "refused" && (sent.status === 408 || sent.status >= 500));

export function openStream(options: { token: Token; page: Page; listener: Listener }): Stream {
  const { token, page, listener } = options;
  const pageId = crypto.randomUUID();
  let link: Link = { kind: "connecting" };
  let attempt: AbortController | null = null;
  let failures = 0;
  let retry: Timer | undefined;
  let refollow: Timer | undefined;
  let refollows = 0;
  let pause: Timer | undefined;
  let wanted: TabId | null = null;
  let followed: TabId | null | undefined;
  let syncing: StreamId | null = null;
  let beat = { time: MiraTime.make(0), at: 0 };
  let heardAt = 0;
  let loss = new AbortController();
  let fleet: Fleet | null = null;
  let logPage: string | null = null;
  let closed = false;
  let finishReconnect = () => {};

  const set = (next: Link) => {
    link = next;
    finishReconnect();
    listener.link(next);
  };
  const settled = () => closed || link.kind === "outdated" || link.kind === "signedOut";
  const heard = (time: MiraTime) => {
    beat = { time, at: Date.now() };
  };
  const time = () =>
    MiraTime.make(beat.time + Math.max(0, Math.floor((Date.now() - beat.at) / 1_000)));
  const liveStream = (): StreamId | null => (link.kind === "live" ? link.streamId : null);

  function stop(next: Link | null) {
    const current = attempt;
    attempt = null;
    current?.abort();
    clearTimeout(retry);
    retry = undefined;
    clearTimeout(refollow);
    refollow = undefined;
    finishReconnect();
    if (next !== null && !settled()) set(next);
  }

  function connect() {
    clearTimeout(retry);
    retry = undefined;
    if (settled() || attempt !== null) return;
    const controller = new AbortController();
    attempt = controller;
    if (link.kind !== "retrying") set({ kind: "connecting" });
    void read(controller).then((end) => {
      if (attempt !== controller) return;
      attempt = null;
      controller.abort();
      if (end === "signedOut" || end === "outdated") return set({ kind: end });
      if (page.hidden()) return set({ kind: "paused" });
      set({ kind: "retrying" });
      const wait = RETRY_MS[Math.min(failures, RETRY_MS.length - 1)];
      failures += 1;
      retry = setTimeout(connect, wait);
    });
  }

  async function reconnect() {
    if (settled()) return;
    if (liveStream() !== null) {
      if (Date.now() - heardAt < SILENCE_MS) return;
      loss.abort();
    }
    stop(null);
    failures = 0;
    connect();
    await new Promise<void>((resolve) => {
      finishReconnect = resolve;
    });
  }

  async function read(controller: AbortController): Promise<End> {
    const lost = new AbortController();
    loss = lost;
    let watchdog: Timer | undefined;
    const expect = (within: number) => {
      clearTimeout(watchdog);
      watchdog = setTimeout(() => controller.abort(), within);
    };
    expect(ANSWER_MS);
    try {
      const held = { log: logPage };
      const response = await fetch("/api/v1/events", {
        headers: {
          Authorization: `Bearer ${token}`,
          "Mira-Page": pageId,
          ...(fleet === null ? {} : { "Mira-Fleet": `${fleet.instance}:${fleet.revision}` }),
          ...(held.log === null ? {} : await logHeaders(held.log)),
        },
        cache: "no-store",
        signal: controller.signal,
      });
      if (response.status === 401) return "signedOut";
      if (!response.ok || response.body === null) return "lost";
      const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
      let buffer = "";
      for (;;) {
        const chunk = await reader.read();
        if (chunk.done || controller.signal.aborted) return "lost";
        expect(SILENCE_MS);
        heardAt = Date.now();
        buffer += chunk.value;
        for (let end = buffer.indexOf("\n\n"); end >= 0; end = buffer.indexOf("\n\n")) {
          const frame = buffer.slice(0, end);
          buffer = buffer.slice(end + 2);
          const outcome = dispatch(frame, lost.signal, held);
          if (outcome !== null) return outcome;
        }
      }
    } catch {
      return "lost";
    } finally {
      clearTimeout(watchdog);
      if (attempt === controller) lost.abort();
    }
  }

  function dispatch(frame: string, lost: AbortSignal, held: { log: string | null }): End | null {
    let event = "message";
    let data = "";
    for (const line of frame.split("\n")) {
      if (line.startsWith("event: ")) event = line.slice("event: ".length);
      else if (line.startsWith("data: ")) data += line.slice("data: ".length);
    }
    switch (event) {
      case "hello": {
        const hello = decodeHello(data);
        if (hello._tag === "Failure" || hello.value.api !== API) return "outdated";
        failures = 0;
        refollows = 0;
        followed = null;
        if (fleet?.instance !== hello.value.instance) fleet = null;
        heard(hello.value.time);
        set({
          kind: "live",
          streamId: hello.value.streamId,
          instance: hello.value.instance,
          time,
          lost,
        });
        void sync();
        return null;
      }
      case "beat": {
        const next = decodeBeat(data);
        if (next._tag === "Failure") return "outdated";
        heard(next.value);
        return null;
      }
      case "fleet": {
        const next = decodeFleet(data);
        if (next._tag === "Failure") return "outdated";
        fleet = next.value;
        listener.fleet(fleet);
        return null;
      }
      case "changes": {
        const changes = decodeChanges(data);
        if (changes._tag === "Failure" || fleet === null) return "outdated";
        fleet = applyChanges(fleet, changes.value);
        listener.fleet(fleet);
        return null;
      }
      case "servers": {
        const servers = decodeServers(data);
        if (servers._tag === "Failure" || link.kind !== "live") return "outdated";
        listener.servers({ ...servers.value, stream: link });
        return null;
      }
      case "log": {
        // Only the first log page can reuse the exact reset offered on this connection.
        if (data === "null" && held.log !== null) data = held.log;
        held.log = null;
        const log = decodeLog(data);
        if (log._tag === "Failure") return "outdated";
        if (log.value.tabId === wanted) {
          logPage = "reset" in log.value && data.length >= 512 ? data : null;
          listener.log(log.value);
        }
        return null;
      }
      default:
        return null;
    }
  }

  async function sync() {
    const streamId = liveStream();
    if (streamId === null || syncing === streamId) return;
    syncing = streamId;
    const streamSignal = attempt?.signal;
    try {
      for (;;) {
        const tab = wanted;
        if (settled() || liveStream() !== streamId || followed === tab) return;
        const req = new AbortController();
        const abortReq = () => req.abort();
        if (streamSignal?.aborted) req.abort();
        else streamSignal?.addEventListener("abort", abortReq, { once: true });
        const deadline = setTimeout(abortReq, FOLLOW_TIMEOUT_MS);
        let sent: Posted;
        try {
          sent = await post(token, "/api/v1/events/follow", { streamId, tabId: tab }, req.signal);
        } finally {
          clearTimeout(deadline);
          streamSignal?.removeEventListener("abort", abortReq);
        }
        if (settled() || liveStream() !== streamId) return;
        if (sent.kind === "signedOut") return stop({ kind: "signedOut" });
        if (sent.kind === "ok") {
          refollows = 0;
          followed = tab;
        } else if (sent.kind === "refused" && sent.status === 404) {
          return attempt?.abort();
        } else {
          if (transient(sent)) {
            followed = undefined;
            clearTimeout(refollow);
            refollow = setTimeout(
              () => void sync(),
              RETRY_MS[Math.min(refollows, RETRY_MS.length - 1)],
            );
            refollows += 1;
          }
          return;
        }
      }
    } finally {
      if (syncing === streamId) syncing = null;
    }
  }

  const visibility = () => {
    if (page.hidden()) {
      if (pause === undefined && !settled()) {
        pause = setTimeout(() => {
          pause = undefined;
          stop({ kind: "paused" });
        }, PAUSE_AFTER_MS);
      }
      return;
    }
    clearTimeout(pause);
    pause = undefined;
    void reconnect();
  };
  const unwatch = page.onChange(visibility);
  const unwatchOnline = page.onOnline(() => {
    if (!page.hidden()) void reconnect();
  });

  connect();
  if (page.hidden()) visibility();

  return {
    follow(tab) {
      if (wanted !== tab) logPage = null;
      wanted = tab;
      void sync();
    },
    reconnect,
    close() {
      stop(null);
      closed = true;
      clearTimeout(pause);
      unwatch();
      unwatchOnline();
    },
  };
}
