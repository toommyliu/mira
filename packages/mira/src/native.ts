export type Native = {
  readonly beginExit: () => boolean;
  readonly beginLogout: () => boolean;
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

export const connected = (): Native => {
  if (native === undefined) throw new Error("Mira's runtime isn't connected");
  return native;
};

export const publishStatus = (message: unknown): void =>
  connected().status(message == null ? null : String(message).toWellFormed());

export const deliver = (id: number, reply: string): void => {
  const settle = pending.get(id);
  if (settle === undefined) return;
  pending.delete(id);
  dialogs.delete(id);
  const settled: Settled = JSON.parse(reply);
  settle(settled);
};

const stringify = JSON.stringify;

const encodeRequest = (request: object): string => {
  const json = stringify("toJSON" in request ? { ...request, toJSON: undefined } : request);
  if (!json.includes("\\u")) return json;
  // Preserve escaped backslashes and pairs written verbatim by JSON.rawJSON.
  const escapes = /(\\\\|\\ud[89ab]..\\ud[c-f]..)|\\ud[89a-f]../gi;
  return json.replace(escapes, (_, keep: string | undefined) => keep ?? "\ufffd");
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
    // Delivery removes the entry before the waiting fiber accepts the reply.
    const waiting = pending.delete(id);
    if (channel === "call") host.cancel(id);
    else if (waiting) {
      dialogs.delete(id);
      host.dismiss(id);
    }
  };
};
