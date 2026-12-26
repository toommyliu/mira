import assert from "node:assert/strict";
import { type RequestListener, type Server, createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { text } from "node:stream/consumers";
import { type TestContext, test } from "node:test";

import { createProxy } from "../live/proxy.ts";

const TAILNET = "https://mac.tail.ts.net:8443";
const LOOPBACK = "http://127.0.0.1:47613";

async function listen(t: TestContext, listener: RequestListener): Promise<number> {
  const server: Server = createServer(listener);
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  return (server.address() as AddressInfo).port;
}

async function mira(t: TestContext, issuedFor: string) {
  const port = await listen(t, async (request, response) => {
    const { host, origin, authorization } = request.headers;
    const body = await text(request);
    if (host !== new URL(issuedFor).host) return response.writeHead(421).end();
    if (request.method === "POST" && origin !== issuedFor) return response.writeHead(403).end();
    if (request.url === "/api/v1/pair") {
      const paired = JSON.parse(body).grant === "secret";
      response.writeHead(paired ? 200 : 403, { "Content-Type": "application/json" });
      return response.end(JSON.stringify(paired ? { token: "issued" } : { error: "refused" }));
    }
    if (authorization !== "Bearer issued") return response.writeHead(401).end();
    response.end(body);
  });
  const page = await listen(t, createProxy(port));
  return (path: string, token: string | null, body: unknown) =>
    fetch(`http://127.0.0.1:${page}/api/v1/${path}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(token === null ? {} : { Authorization: `Bearer ${token}` }),
      },
      body: JSON.stringify(body),
    });
}

for (const [name, issuedFor, pasted] of [
  ["a Tailscale link", TAILNET, `${TAILNET}/pair#secret`],
  ["a link for this Mac", LOOPBACK, `${LOOPBACK}/pair#secret`],
  ["only the code from a link", LOOPBACK, "secret"],
] as const) {
  test(`the live page pairs with ${name} and stays signed in`, async (t) => {
    const post = await mira(t, issuedFor);
    const paired = await post("pair", null, { grant: pasted });
    assert.equal(paired.status, 200);
    const { token } = await paired.json();
    const reply = await post("commands", token, { type: "stop" });
    assert.equal(reply.status, 200);
    assert.deepEqual(await reply.json(), { type: "stop" });
    assert.equal((await post("commands", null, {})).status, issuedFor === LOOPBACK ? 401 : 421);
  });
}

test("the live page passes on a refused link", async (t) => {
  const post = await mira(t, TAILNET);
  assert.equal((await post("pair", null, { grant: `${TAILNET}/pair#old` })).status, 403);
});
