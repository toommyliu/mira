import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

import { type Answer, type WebToast, root } from "./catalog.ts";

const CHROME =
  process.env["CHROME"] ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const WORKERS = 4;
const WINDOWS = {
  web: { width: 1100, height: 720, mobile: false },
  "web-phone": { width: 390, height: 780, mobile: true },
} as const;
const THEMES = ["dark", "light"] as const;

type Context = keyof typeof WINDOWS;
type Theme = (typeof THEMES)[number];
type Shot = { toast: WebToast; context: Context; theme: Theme };
type Page = {
  call: (method: string, params?: object) => Promise<Record<string, any>>;
  run: <T>(expression: string) => Promise<T>;
};

function inPage(answer: Answer | undefined, breaks: string | undefined) {
  const real = window.fetch.bind(window);
  const drop = new AbortController();
  let release = () => {};
  const released = new Promise<void>((resolve) => {
    release = resolve;
  });
  const json = (status: number, body: unknown) =>
    new Response(JSON.stringify(body), {
      status,
      headers: { "Content-Type": "application/json" },
    });
  const reply = (index: number) => {
    const { status, ...body } = (Array.isArray(answer) ? answer[index] : answer) as {
      status: number;
    };
    return { status, body };
  };
  Object.assign(window, { releaseAnswer: release, holdAnswer: false });
  window.fetch = async (input, init) => {
    const path = new URL(String(input), location.href).pathname;
    if (path === "/api/v1/events") {
      const signals = [drop.signal, ...(init?.signal ? [init.signal] : [])];
      return real(input, { ...init, signal: AbortSignal.any(signals) });
    }
    if (!path.startsWith("/api/v1/commands") || answer === undefined) return real(input, init);
    if (answer === "unreachable") throw new TypeError("Failed to fetch");
    if (answer === "lost") {
      setTimeout(() => drop.abort(), 100);
      return new Promise<Response>(() => {});
    }
    if ((window as unknown as { holdAnswer: boolean }).holdAnswer) await released;
    if (path === "/api/v1/commands") return json(reply(0).status, reply(0).body);
    const { commands } = JSON.parse(String(init?.body)) as { commands: unknown[] };
    return json(
      200,
      commands.map((_, index) => reply(index)),
    );
  };
  if (breaks === "clipboard") {
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: () => Promise.reject(new DOMException("denied", "NotAllowedError")) },
    });
  }
  if (breaks === "files") {
    Object.assign(window, {
      showSaveFilePicker: async () => ({
        createWritable: () => Promise.reject(new DOMException("denied", "NotAllowedError")),
      }),
    });
  }
  if (breaks === "storage") {
    const save = Storage.prototype.setItem;
    Storage.prototype.setItem = function setItem(key, value) {
      if (key.includes("redact")) throw new DOMException("full", "QuotaExceededError");
      save.call(this, key, value);
    };
  }
}

function locate(name: string, within: string): { x: number; y: number } | null {
  const special: Record<string, string> = {
    confirm: '[role="alertdialog"] [data-variant="danger"]',
    server: '.servers .server:not([aria-disabled="true"]):not([aria-current="true"])',
  };
  const controls = "a, button, [role=button], [role=menuitem], [role=checkbox], [role=switch]";
  const named = (element: Element) =>
    (element.getAttribute("aria-label") ?? element.textContent ?? "").trim() === name;
  const found = [...document.querySelectorAll<HTMLElement>(special[name] ?? controls)].find(
    (element) =>
      (name in special || (named(element) && element.closest(within) !== null)) &&
      element.getAttribute("aria-disabled") !== "true" &&
      !element.matches(":disabled, [inert] *") &&
      element.getClientRects().length > 0,
  );
  if (found === undefined) return null;
  found.scrollIntoView({ block: "center", behavior: "instant" });
  const { left, top, width, height } = found.getBoundingClientRect();
  return { x: left + width / 2, y: top + height / 2 };
}

async function until<T>(what: string, attempt: () => Promise<T | null | false>): Promise<T> {
  const deadline = Date.now() + 10_000;
  for (;;) {
    const value = await attempt();
    if (value !== null && value !== false) return value;
    if (Date.now() > deadline) throw new Error(`${what} never appeared`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

async function openChrome(profile: string) {
  const chrome = spawn(
    CHROME,
    ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run"],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  let printed = "";
  const address = await new Promise<string>((resolve, reject) => {
    chrome.once("error", reject);
    chrome.once("exit", () => reject(new Error(`Chrome stopped: ${printed}`)));
    chrome.stderr.on("data", (chunk) => {
      printed += String(chunk);
      const found = /listening on (ws:\S+)/.exec(printed)?.[1];
      if (found !== undefined) resolve(found);
    });
  });
  const socket = new WebSocket(address);
  await once(socket, "open");
  const waiting = new Map<number, PromiseWithResolvers<Record<string, any>>>();
  let sent = 0;
  socket.addEventListener("message", ({ data }) => {
    const { id, result, error } = JSON.parse(String(data));
    const call = waiting.get(id);
    waiting.delete(id);
    if (error === undefined) call?.resolve(result);
    else call?.reject(new Error(error.message));
  });
  const call = (method: string, params: object = {}, sessionId?: string) => {
    const answer = Promise.withResolvers<Record<string, any>>();
    waiting.set(++sent, answer);
    socket.send(JSON.stringify({ id: sent, method, params, sessionId }));
    return answer.promise;
  };
  return {
    call,
    async close() {
      const gone = once(chrome, "exit");
      socket.close();
      chrome.kill();
      await gone;
      chrome.stderr.destroy();
    },
  };
}

async function shoot(page: Page, { toast, context, theme }: Shot, site: string, folder: string) {
  const { web } = toast;
  const size = WINDOWS[context];
  const press = async (name: string, within = "body") => {
    const at = await until(name, () =>
      page.run<ReturnType<typeof locate>>(
        `(${locate})(${JSON.stringify(name)}, ${JSON.stringify(within)})`,
      ),
    );
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
      const button = type === "mouseMoved" ? "none" : "left";
      await page.call("Input.dispatchMouseEvent", { type, ...at, button, clickCount: 1 });
    }
  };
  await page.call("Emulation.setDeviceMetricsOverride", { ...size, deviceScaleFactor: 2 });
  await page.call("Emulation.setEmulatedMedia", {
    features: [
      { name: "prefers-reduced-motion", value: "reduce" },
      { name: "prefers-color-scheme", value: theme },
    ],
  });
  await page.call("Page.enable");
  await page.call("Page.addScriptToEvaluateOnNewDocument", {
    source: `localStorage.setItem("mira.theme", "${theme}");
      (${inPage})(${JSON.stringify(web.answer)}, ${JSON.stringify(web.breaks)});`,
  });
  await page.call("Page.navigate", { url: new URL(web.at, site).href });
  await until("the dashboard", () => page.run<boolean>('document.querySelector(".app") !== null'));
  for (const name of web.select ?? []) await press(`Select ${name}`);
  if (web.redact) await press("Redact");
  if (web.leave) await page.run("window.holdAnswer = true");
  for (const name of web.press) await press(name, web.select ? ".bulk-bar" : "body");
  if (web.leave) {
    await page.run(
      'history.pushState(null, "", "/"); dispatchEvent(new PopStateEvent("popstate"))',
    );
    await until("the other page", () =>
      page.run<boolean>('!document.body.textContent.includes("Starts at")'),
    );
    await page.run("window.releaseAnswer()");
  }
  const wanted = Array.isArray(web.answer) ? web.answer.length : 1;
  await until("the toast", () =>
    page.run<boolean>(`document.querySelectorAll(".toast").length >= ${wanted}`),
  );
  await page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 1 });
  await page.run("Promise.allSettled(document.getAnimations().map((each) => each.finished))");
  const shown = await page.run<{ text: string; card: number[] }[]>(
    `[...document.querySelectorAll(".toast")].map((toast) => {
      const { left, top, width, height } = toast.getBoundingClientRect();
      return { text: toast.textContent, card: [left, top, width, height] };
    })`,
  );
  const errors = [web.answer]
    .flat()
    .flatMap((answer) => (typeof answer === "object" ? (answer.error ?? []) : []));
  const fixed = toast.source.map(({ text }) => text).filter((text) => !text.includes("${"));
  const missing = [...errors, ...fixed].find(
    (text) => !shown.some((card) => card.text.includes(text)),
  );
  if (missing !== undefined) {
    throw new Error(
      `no toast says "${missing}": ${shown.map(({ text }) => text.trim()).join(" / ")}`,
    );
  }
  const { data } = await page.call("Page.captureScreenshot", { format: "png" });
  const name = `toast@${toast.id}@${context}`;
  await writeFile(join(folder, `${name}-${theme}.png`), Buffer.from(data, "base64"));
  const layout = {
    window: [size.width, size.height],
    cards: shown.map(({ card }) => card),
    texts: shown.map(({ text }) => text.trim()),
  };
  await writeFile(join(folder, `${name}.json`), JSON.stringify(layout));
}

export async function captureWeb(toasts: readonly WebToast[], folder: string): Promise<void> {
  const web = join(root, "packages/web");
  const require = createRequire(join(web, "package.json"));
  const { createServer } = await import(pathToFileURL(require.resolve("vite")).href);
  const profile = await mkdtemp(join(tmpdir(), "mira-toasts-"));
  const server = await createServer({
    root: web,
    configFile: join(web, "demo/vite.config.ts"),
    cacheDir: join(root, "target/toasts-vite"),
    logLevel: "error",
    server: { port: 0, strictPort: false, hmr: false },
  });
  await server.listen();
  const chrome = await openChrome(profile);
  const failures: string[] = [];
  const shots = toasts.flatMap((toast) =>
    toast.contexts.flatMap((context) => THEMES.map((theme) => ({ toast, context, theme }))),
  );
  const take = async (shot: Shot) => {
    const { browserContextId } = await chrome.call("Target.createBrowserContext");
    const { targetId } = await chrome.call("Target.createTarget", {
      url: "about:blank",
      browserContextId,
    });
    const { sessionId } = await chrome.call("Target.attachToTarget", { targetId, flatten: true });
    const call: Page["call"] = (method, params) => chrome.call(method, params, sessionId);
    const page: Page = {
      call,
      async run(expression) {
        const { result, exceptionDetails } = await call("Runtime.evaluate", {
          expression,
          awaitPromise: true,
          returnByValue: true,
        });
        if (exceptionDetails) throw new Error(exceptionDetails.exception?.description);
        return result.value;
      },
    };
    await shoot(page, shot, server.resolvedUrls.local[0], folder)
      .catch((error: Error) => {
        failures.push(`${shot.toast.id} in ${shot.context}, ${shot.theme}: ${error.message}`);
      })
      .finally(() => chrome.call("Target.disposeBrowserContext", { browserContextId }));
  };
  try {
    const first = shots.shift();
    if (first !== undefined) await take(first);
    await Promise.all(
      Array.from({ length: WORKERS }, async () => {
        for (let shot = shots.shift(); shot !== undefined; shot = shots.shift()) await take(shot);
      }),
    );
  } finally {
    await chrome.close();
    await server.close();
    await rm(profile, { recursive: true, force: true });
  }
  if (failures.length > 0) throw new Error(`Couldn't capture:\n${failures.join("\n")}`);
}
