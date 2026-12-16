export type Native = {
  readonly status: (message: string | null) => void;
  readonly call: (id: number, request: string) => void;
  readonly cancel: (id: number) => void;
  readonly ask: (id: number, request: string) => void;
  readonly dismiss: (id: number) => void;
};

export type Settled = { readonly ok: unknown } | { readonly error: string };

export type Channel = "call" | "ask";

const MAX_OPEN_DIALOGS = 100;

let native: Native | undefined;
let lastId = 0;
const pending = new Map<number, (settled: Settled) => void>();
const dialogs = new Set<number>();

export const connect = (host: Native): void => {
  native = host;
};

const connected = (): Native => {
  if (native === undefined) throw new Error("Mira's runtime isn't connected");
  return native;
};

export const publishStatus = (message: unknown): void =>
  connected().status(message == null ? null : String(message).toWellFormed());

export const deliver = (id: number, settled: Settled): void => {
  const settle = pending.get(id);
  if (settle === undefined) return;
  pending.delete(id);
  dialogs.delete(id);
  settle(settled);
};

const encodeRequest = (request: object): string => {
  const json = JSON.stringify(request);
  if (!json.includes("\\u") || !/\\ud[89a-f]/i.test(json)) return json;
  // Preserve escaped backslashes and pairs written verbatim by JSON.rawJSON.
  const escapes = /(\\\\|\\ud[89ab]..\\ud[c-f]..)|\\ud[89a-f]../gi;
  let start = 0;
  let result = "";
  for (const match of json.matchAll(escapes)) {
    if (match[1] !== undefined) continue;
    result += json.slice(start, match.index) + "\ufffd";
    start = match.index + match[0].length;
  }
  return start === 0 ? json : result + json.slice(start);
};

export const send = (
  channel: Channel,
  request: object,
  settle: (settled: Settled) => void,
): (() => void) => {
  const host = connected();
  if (channel === "ask" && dialogs.size >= MAX_OPEN_DIALOGS)
    throw new Error(`A script can have at most ${MAX_OPEN_DIALOGS} dialogs open at once`);
  const id = ++lastId;
  host[channel](id, encodeRequest(request));
  pending.set(id, settle);
  if (channel === "ask") dialogs.add(id);
  return () => {
    if (!pending.delete(id)) return;
    dialogs.delete(id);
    if (channel === "call") host.cancel(id);
    else host.dismiss(id);
  };
};
