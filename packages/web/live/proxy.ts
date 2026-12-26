import { type IncomingMessage, type ServerResponse, request as connect } from "node:http";
import { pipeline } from "node:stream";
import { text } from "node:stream/consumers";

const LOOPBACK = "http://127.0.0.1:47613";

type Caller = { origin: string; token: string | null };

function callerOf(request: IncomingMessage): Caller {
  const [, origin, token] = /^Bearer (\S+) (\S+)$/.exec(request.headers.authorization ?? "") ?? [];
  return origin === undefined || token === undefined
    ? { origin: LOOPBACK, token: null }
    : { origin, token };
}

function invitation(pasted: string): { origin: string; grant: string } {
  if (!URL.canParse(pasted)) return { origin: LOOPBACK, grant: pasted };
  const link = new URL(pasted);
  return { origin: link.origin, grant: link.hash.slice(1) };
}

function fail(response: ServerResponse) {
  if (!response.headersSent) response.writeHead(502).end();
  else if (!response.writableEnded) response.destroy();
}

// Mira only accepts a grant or token from the origin it was issued for, so the browser's token
// carries that origin and each request is sent on as if it came from there.
export function createProxy(port: number) {
  function send(request: IncomingMessage, response: ServerResponse, caller: Caller) {
    const { authorization: _, ...headers } = request.headers;
    const sent = connect({
      host: "127.0.0.1",
      port,
      path: request.url,
      method: request.method,
      headers: {
        ...headers,
        host: new URL(caller.origin).host,
        origin: caller.origin,
        ...(caller.token === null ? {} : { authorization: `Bearer ${caller.token}` }),
      },
    });
    sent.on("error", () => fail(response));
    response.on("close", () => sent.destroy());
    return sent;
  }

  async function pair(request: IncomingMessage, response: ServerResponse) {
    const { origin, grant } = invitation(JSON.parse(await text(request)).grant);
    const body = JSON.stringify({ grant });
    const sent = send(request, response, { origin, token: callerOf(request).token });
    sent.setHeader("content-length", Buffer.byteLength(body));
    sent.setHeader("accept-encoding", "identity");
    sent.end(body);
    const reply = await new Promise<IncomingMessage>((resolve, reject) => {
      sent.on("response", resolve).on("error", reject);
    });
    const answer = JSON.parse((await text(reply)) || "{}");
    if (reply.statusCode === 200) answer.token = `${origin} ${answer.token}`;
    response.writeHead(reply.statusCode ?? 502, { "Content-Type": "application/json" });
    response.end(JSON.stringify(answer));
  }

  return (request: IncomingMessage, response: ServerResponse) => {
    if (request.url === "/api/v1/pair") {
      pair(request, response).catch(() => fail(response));
      return;
    }
    const sent = send(request, response, callerOf(request));
    sent.on("response", (reply) => {
      response.writeHead(reply.statusCode ?? 502, reply.headers);
      pipeline(reply, response, () => {});
    });
    request.pipe(sent);
  };
}
