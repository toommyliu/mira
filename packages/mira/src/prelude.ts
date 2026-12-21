import { AbortController, AbortSignal, reportListenerErrors } from "./abort.ts";
import { connect, deliver, type Native } from "./native.ts";
import { inputs } from "./inputs.ts";

type Level = "debug" | "info" | "warn" | "error";

type Host = Native & {
  readonly inputs: string;
  readonly now: () => number;
  readonly log: (level: Level, message: string) => void;
};

type Timer = { readonly id: number; readonly at: number; readonly run: () => void };

const describe = (value: unknown): string => {
  if (typeof value === "string") return value;
  if (value instanceof Error) {
    const header = `${value.name}: ${value.message}`;
    return value.stack ? `${header}\n${value.stack}` : header;
  }
  try {
    return JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
};

const encodeUtf8 = (text: string): Uint8Array => {
  const bytes: number[] = [];
  for (const character of text.toWellFormed()) {
    const code = character.codePointAt(0) ?? 0;
    if (code < 0x80) bytes.push(code);
    else if (code < 0x800) bytes.push(0xc0 | (code >> 6), 0x80 | (code & 63));
    else if (code < 0x10000)
      bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    else
      bytes.push(
        0xf0 | (code >> 18),
        0x80 | ((code >> 12) & 63),
        0x80 | ((code >> 6) & 63),
        0x80 | (code & 63),
      );
  }
  return new Uint8Array(bytes);
};

const decodeUtf8 = (bytes: Uint8Array): string => {
  let text = "";
  let index = 0;
  while (index < bytes.length) {
    const lead = bytes[index++] ?? 0;
    if (lead < 0x80) {
      text += String.fromCharCode(lead);
      continue;
    }
    if (lead < 0xc2 || lead > 0xf4) {
      text += "\ufffd";
      continue;
    }

    let remaining = lead < 0xe0 ? 1 : lead < 0xf0 ? 2 : 3;
    let code = lead & (0x3f >> remaining);
    let lower = lead === 0xe0 ? 0xa0 : lead === 0xf0 ? 0x90 : 0x80;
    let upper = lead === 0xed ? 0x9f : lead === 0xf4 ? 0x8f : 0xbf;
    while (remaining > 0) {
      const byte = bytes[index];
      if (byte === undefined || byte < lower || byte > upper) {
        code = 0xfffd;
        break;
      }
      code = (code << 6) | (byte & 0x3f);
      index++;
      remaining--;
      lower = 0x80;
      upper = 0xbf;
    }
    text += String.fromCodePoint(code);
  }
  return text;
};

const freeze = (value: unknown): unknown => {
  if (typeof value === "object" && value !== null) {
    for (const item of Object.values(value)) freeze(item);
    Object.freeze(value);
  }
  return value;
};

export function install(host: Host) {
  connect(host);
  inputs.values = freeze(JSON.parse(host.inputs)) as Readonly<Record<string, unknown>>;
  const timers = new Map<number, Timer>();
  let lastId = 0;
  let earliest: number | undefined;
  const nextDeadline = () => {
    if (earliest === undefined) {
      earliest = Infinity;
      for (const timer of timers.values()) earliest = Math.min(earliest, timer.at);
    }
    return earliest;
  };
  const schedule = (id: number, delay: unknown, run: () => void) => {
    timers.set(id, { id, at: host.now() + Math.max(0, Number(delay) || 0), run });
    earliest = undefined;
  };
  const clear = (id: unknown) => {
    if (timers.delete(Number(id))) earliest = undefined;
  };
  const log = (level: Level, message: string) => host.log(level, message.toWellFormed());
  const console = Object.fromEntries(
    (["debug", "info", "warn", "error"] as const).map((level) => [
      level,
      (...values: unknown[]) => log(level, values.map(describe).join(" ")),
    ]),
  );
  reportListenerErrors((error) => log("error", describe(error)));
  Object.assign(globalThis, {
    AbortController,
    AbortSignal,
    setTimeout: (callback: (...args: unknown[]) => void, delay?: unknown, ...args: unknown[]) => {
      const id = ++lastId;
      schedule(id, delay, () => callback(...args));
      return id;
    },
    setInterval: (callback: (...args: unknown[]) => void, delay?: unknown, ...args: unknown[]) => {
      const id = ++lastId;
      const tick = () => {
        schedule(id, Math.max(1, Number(delay) || 0), tick);
        callback(...args);
      };
      schedule(id, Math.max(1, Number(delay) || 0), tick);
      return id;
    },
    clearTimeout: clear,
    clearInterval: clear,
    console: { ...console, log: console["info"] },
    performance: { now: () => host.now() },
    TextEncoder: class {
      get encoding() {
        return "utf-8";
      }
      encode(text = "") {
        return encodeUtf8(String(text));
      }
    },
    TextDecoder: class {
      get encoding() {
        return "utf-8";
      }
      decode(input?: ArrayBuffer | ArrayBufferView) {
        if (input === undefined) return "";
        const bytes = ArrayBuffer.isView(input)
          ? new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
          : new Uint8Array(input);
        return decodeUtf8(bytes);
      }
    },
  });
  return {
    deliver,
    nextTimer: (): number => {
      const at = nextDeadline();
      return at === Infinity ? -1 : Math.max(0, at - host.now());
    },
    runTimers: (): void => {
      if (timers.size === 0) return;
      const now = host.now();
      if (now < nextDeadline()) return;
      const due: Timer[] = [];
      for (const timer of timers.values()) {
        if (timer.at <= now) due.push(timer);
      }
      if (due.length > 1) due.sort((a, b) => a.at - b.at);
      for (const timer of due) {
        if (timers.get(timer.id) !== timer) continue;
        clear(timer.id);
        timer.run();
      }
    },
  };
}
