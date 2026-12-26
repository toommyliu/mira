import { settle } from "@ui-sdk/core/testing";
import { render } from "@solidjs/web";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import page from "../index.html?raw";
import { ThemeMenu } from "../src/theme-menu.tsx";
import { savedTheme, showTheme } from "../src/theme.ts";
import { only } from "./fixtures.ts";

let unmount: (() => void) | undefined;
let metas: Element[] = [];

function mount() {
  unmount?.();
  document.body.replaceChildren();
  unmount = render(() => <ThemeMenu />, document.body.appendChild(document.createElement("div")));
}

function visit() {
  delete document.documentElement.dataset.theme;
  for (const meta of metas) meta.remove();
  metas = [
    ...new DOMParser()
      .parseFromString(page, "text/html")
      .querySelectorAll('meta[name="theme-color"]'),
  ];
  document.head.append(...metas);
  showTheme(savedTheme());
  mount();
}

beforeEach(visit);
afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

const trigger = () => only([...document.querySelectorAll<HTMLElement>(".theme-trigger")]);
const choices = () => [...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')];
const applied = () => document.documentElement.dataset.theme;
const toolbar = (device: "light" | "dark") =>
  metas
    .find((meta) =>
      ["all", `(prefers-color-scheme: ${device})`].includes(meta.getAttribute("media") ?? "all"),
    )
    ?.getAttribute("content");

async function choose(name: string) {
  trigger().click();
  await settle();
  only(choices().filter((choice) => choice.textContent?.trim() === name)).click();
  await settle();
}

test("the theme follows the device until another is chosen", async () => {
  expect(applied()).toBeUndefined();
  expect([toolbar("light"), toolbar("dark")]).toEqual(["#f4f4f4", "#121212"]);

  trigger().click();
  await settle();
  expect(choices().map((choice) => [choice.textContent?.trim(), choice.ariaChecked])).toEqual([
    ["System", "true"],
    ["Light", "false"],
    ["Dark", "false"],
  ]);
});

for (const [name, theme, color] of [
  ["Light", "light", "#f4f4f4"],
  ["Dark", "dark", "#121212"],
] as const) {
  test(`choosing ${name} applies to the page and the browser's toolbar, now and on the next visit`, async () => {
    await choose(name);
    for (const again of [false, true]) {
      if (again) visit();
      expect(applied()).toBe(theme);
      expect([toolbar("light"), toolbar("dark")]).toEqual([color, color]);
      expect(trigger().ariaLabel).toBe(`Theme: ${name}`);
    }
  });
}

test("choosing System follows the device again", async () => {
  await choose("Dark");
  await choose("System");
  for (const again of [false, true]) {
    if (again) visit();
    expect(applied()).toBeUndefined();
    expect([toolbar("light"), toolbar("dark")]).toEqual(["#f4f4f4", "#121212"]);
    expect(trigger().ariaLabel).toBe("Theme: System");
  }
});

test("the menu keeps showing this page's theme after another tab saves one", async () => {
  localStorage.setItem("mira.theme", "dark");
  mount();
  expect(trigger().ariaLabel).toBe("Theme: System");
  await choose("Dark");
  expect(applied()).toBe("dark");
});

test("the tooltip shows only while the pointer is on the button and the menu is closed", async () => {
  const button = trigger();
  const tip = () => only([...document.querySelectorAll('[role="tooltip"]')]);
  button.getBoundingClientRect = () => new DOMRect(0, 0, 28, 28);
  tip().getBoundingClientRect = () => new DOMRect(0, 32, 120, 28);
  const point = (type: string, y: number, target: Element = button) =>
    target.dispatchEvent(
      new PointerEvent(type, {
        pointerType: "mouse",
        clientX: 14,
        clientY: y,
        bubbles: type !== "pointerenter" && type !== "pointerleave",
      }),
    );
  const shown = () => tip().hasAttribute("data-open");
  const enter = () => point("pointerenter", 14);
  const leave = () => {
    point("pointerleave", 34);
    point("pointermove", 34, document.body);
  };

  enter();
  await settle();
  expect(shown()).toBe(false);
  point("pointerdown", 14);
  await settle();
  leave();
  only(choices().filter((choice) => choice.textContent?.trim() === "Dark")).click();
  await new Promise((done) => setTimeout(done, 700));
  expect(choices()).toHaveLength(0);
  expect(shown()).toBe(false);

  enter();
  await vi.waitFor(() => expect(shown()).toBe(true));
  leave();
  await settle();
  expect(shown()).toBe(false);

  enter();
  await vi.waitFor(() => expect(shown()).toBe(true));
  point("pointerdown", 14);
  await settle();
  expect(choices()).toHaveLength(3);
  expect(shown()).toBe(false);
  leave();
  enter();
  await settle();
  expect(shown()).toBe(false);
});

test("a saved theme that can't be read follows the device", () => {
  localStorage.setItem("mira.theme", "sepia");
  expect(savedTheme()).toBe("system");

  vi.stubGlobal("localStorage", {
    getItem() {
      throw new DOMException("denied", "SecurityError");
    },
  });
  expect(savedTheme()).toBe("system");
});
