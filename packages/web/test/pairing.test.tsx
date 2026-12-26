import { render } from "@solidjs/web";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "../src/App.tsx";
// App loads the dashboard lazily, and a cold load can outlast vi.waitFor.
import "../src/shell.tsx";

const LINK = "https://my-mac.example.ts.net/pair#code";

let unmount: (() => void) | undefined;
let grants: string[];
let answer: () => Response;

beforeEach(() => {
  grants = [];
  answer = () => Response.json({ token: "token" });
  vi.stubGlobal("fetch", (path: string, init?: RequestInit) => {
    if (path !== "/api/v1/pair") return new Promise<Response>(() => {});
    grants.push(JSON.parse(String(init?.body)).grant);
    return Promise.resolve(answer());
  });
});
afterEach(() => {
  unmount?.();
  unmount = undefined;
  vi.unstubAllGlobals();
  localStorage.clear();
  history.replaceState(null, "", "/");
  document.body.replaceChildren();
});

function open(path: string) {
  history.replaceState(null, "", path);
  const root = document.body.appendChild(document.createElement("div"));
  unmount = render(() => <App />, root);
}

const text = () => document.body.textContent;

function paste(link: string) {
  const box = document.querySelector("input");
  if (box === null) throw new Error("No box for the pairing link");
  box.setRangeText(link, box.selectionStart ?? 0, box.selectionEnd ?? 0, "end");
  box.dispatchEvent(new InputEvent("input", { bubbles: true }));
}

test("pasting a pairing link pairs without another step", async () => {
  open("/");
  paste(LINK);
  await vi.waitFor(() => expect(localStorage.getItem("mira.session")).toContain("token"));
  await vi.waitFor(() => expect(text()).not.toContain("This browser isn't paired"));
  expect(text()).not.toContain("Pair this browser");
  expect(grants).toEqual([LINK]);
});

test("a refused link leaves the box ready for another one", async () => {
  answer = () => new Response(null, { status: 403 });
  open("/");
  paste(LINK);
  await vi.waitFor(() => expect(text()).toContain("That link was already used"));
  answer = () => Response.json({ token: "token" });
  paste(`${LINK}-2`);
  await vi.waitFor(() => expect(text()).not.toContain("This browser isn't paired"));
  expect(grants).toEqual([LINK, `${LINK}-2`]);
});

test("an opened link is only used once Connect is pressed", async () => {
  answer = () => new Response(null, { status: 502 });
  open("/pair#code");
  await vi.waitFor(() => expect(text()).toContain("Pair this browser"));
  expect(grants).toEqual([]);
  document.querySelector("button")?.click();
  await vi.waitFor(() => expect(text()).toContain("Mira didn't answer"));
  answer = () => Response.json({ token: "token" });
  document.querySelector("button")?.click();
  await vi.waitFor(() => expect(text()).not.toContain("Pair this browser"));
  expect(grants).toEqual(["code", "code"]);
});
