import { AbortController, AbortSignal, reportListenerErrors } from "./abort.ts";
import { connect, takePending, type Native } from "./native.ts";
import { inputs } from "./inputs.ts";

type Level = "debug" | "info" | "warn" | "error";

type Host = Native & {
  readonly inputs: string;
  readonly encodeUtf8: (text: string) => Uint8Array;
  readonly utf8Decoder: (
    fatal: boolean,
    ignoreBOM: boolean,
  ) => (bytes: Uint8Array, stream: boolean) => string;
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

const utf8Label =
  /^[\t\n\f\r ]*(?:utf-?8|unicode-1-1-utf-8|unicode11utf8|(?:x-)?unicode20utf8)[\t\n\f\r ]*$/i;
const emptyBytes = new Uint8Array();

function checkDecoderOptions(options: unknown) {
  if (options != null && typeof options !== "object" && typeof options !== "function") {
    throw new TypeError("Expected an options object");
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
        return host.encodeUtf8(String(text).toWellFormed());
      }
    },
    TextDecoder: class {
      #fatal: boolean;
      #ignoreBOM: boolean;
      #decode: ReturnType<Host["utf8Decoder"]>;

      constructor(label = "utf-8", options?: { fatal?: boolean; ignoreBOM?: boolean }) {
        checkDecoderOptions(options);
        if (!utf8Label.test(label)) throw new RangeError("Only UTF-8 is supported");
        this.#fatal = Boolean(options?.fatal);
        this.#ignoreBOM = Boolean(options?.ignoreBOM);
        this.#decode = host.utf8Decoder(this.#fatal, this.#ignoreBOM);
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

        // Reading stream can detach or shrink the view.
        const stream = Boolean(options?.stream);
        return this.#decode(bytes.byteLength === 0 ? emptyBytes : bytes, stream);
      }
    },
  });
  return {
    takePending,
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
