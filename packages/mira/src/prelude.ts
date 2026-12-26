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

const utf8Label =
  /^[\t\n\f\r ]*(?:utf-?8|unicode-1-1-utf-8|unicode11utf8|(?:x-)?unicode20utf8)[\t\n\f\r ]*$/i;
const emptyBytes = new Uint8Array();

function checkDecoderOptions(options: unknown) {
  if (options != null && typeof options !== "object" && typeof options !== "function") {
    throw new TypeError("Expected an options object");
  }
}

class TextDecoder {
  #fatal: boolean;
  #ignoreBOM: boolean;
  #bomSeen = false;
  #pending: { code: number; remaining: number; lower: number; upper: number } | undefined;

  constructor(label = "utf-8", options?: { fatal?: boolean; ignoreBOM?: boolean }) {
    checkDecoderOptions(options);
    if (!utf8Label.test(label)) throw new RangeError("Only UTF-8 is supported");
    this.#fatal = Boolean(options?.fatal);
    this.#ignoreBOM = Boolean(options?.ignoreBOM);
  }

  get encoding() {
    return "utf-8";
  }

  get fatal() {
    return this.#fatal;
  }

  get ignoreBOM() {
    return this.#ignoreBOM;
  }

  #invalid() {
    if (this.#fatal) {
      this.#pending = undefined;
      this.#bomSeen = false;
      throw new TypeError("Invalid UTF-8");
    }
    return "\ufffd";
  }

  decode(input?: ArrayBufferLike | ArrayBufferView, options?: { stream?: boolean }) {
    checkDecoderOptions(options);
    let bytes: Uint8Array = emptyBytes;
    if (ArrayBuffer.isView(input)) {
      bytes = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    } else if (input instanceof ArrayBuffer || input instanceof SharedArrayBuffer) {
      bytes = new Uint8Array(input);
    } else if (input !== undefined) {
      throw new TypeError("Expected an ArrayBuffer or view");
    }

    const stream = Boolean(options?.stream);
    let code = this.#pending?.code ?? 0;
    let remaining = this.#pending?.remaining ?? 0;
    let lower = this.#pending?.lower ?? 0x80;
    let upper = this.#pending?.upper ?? 0xbf;
    let text = "";
    let index = 0;
    while (index < bytes.length) {
      const byte = bytes[index] ?? 0;
      if (remaining === 0) {
        index++;
        if (byte < 0x80) text += String.fromCharCode(byte);
        else if (byte < 0xc2 || byte > 0xf4) text += this.#invalid();
        else {
          remaining = byte < 0xe0 ? 1 : byte < 0xf0 ? 2 : 3;
          code = byte & (0x3f >> remaining);
          lower = byte === 0xe0 ? 0xa0 : byte === 0xf0 ? 0x90 : 0x80;
          upper = byte === 0xed ? 0x9f : byte === 0xf4 ? 0x8f : 0xbf;
        }
        continue;
      }

      if (byte < lower || byte > upper) {
        text += this.#invalid();
        remaining = 0;
        continue;
      }
      index++;
      code = (code << 6) | (byte & 0x3f);
      lower = 0x80;
      upper = 0xbf;
      if (--remaining === 0) text += String.fromCodePoint(code);
    }

    if (!stream && remaining > 0) text += this.#invalid();
    this.#pending = stream && remaining > 0 ? { code, remaining, lower, upper } : undefined;
    const stripBOM = !this.#ignoreBOM && !this.#bomSeen && text.startsWith("\ufeff");
    this.#bomSeen = stream && (this.#bomSeen || text.length > 0);
    return stripBOM ? text.slice(1) : text;
  }
}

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
  let earliest: number | undefined = Infinity;
  const nextDeadline = () => {
    if (earliest === undefined) {
      earliest = Infinity;
      for (const timer of timers.values()) earliest = Math.min(earliest, timer.at);
    }
    return earliest;
  };
  const schedule = (id: number, delay: unknown, run: () => void) => {
    const at = host.now() + Math.max(0, Number(delay) || 0);
    timers.set(id, { id, at, run });
    if (earliest !== undefined && at < earliest) earliest = at;
  };
  const clear = (id: unknown) => {
    const key = Number(id);
    if (timers.get(key)?.at === earliest) earliest = undefined;
    timers.delete(key);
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
    TextDecoder,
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
