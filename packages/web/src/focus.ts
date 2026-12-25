import { createFocusRecovery, keepFocus } from "@ui-sdk/core";
import { createEffect, createMemo, onCleanup } from "solid-js";

type Next = (gone: HTMLElement) => HTMLElement | null | undefined;

const DIALOG = '[role="dialog"], [role="alertdialog"]';

export const pageTitle = () => document.getElementById("pane-title");

const recovery = createFocusRecovery<{ next: Next | undefined }>({
  fallback: ({ el, props }) =>
    el.closest(DIALOG) === null
      ? (props.next?.(el) ?? document.querySelector<HTMLElement>(DIALOG) ?? pageTitle())
      : null,
});

export function recoverFocus(next?: Next) {
  let unbind: (() => void) | undefined;
  onCleanup(() => unbind?.());
  return (element: HTMLElement) => {
    unbind = recovery.bind(element, { key: "", props: { next } });
  };
}

export function returnFocus() {
  const opener = document.activeElement;
  return () =>
    opener instanceof HTMLElement && opener !== document.body && opener.isConnected
      ? opener
      : pageTitle();
}

export function scrollToRow(row: Element | null | undefined): void {
  row?.scrollIntoView({ block: "nearest" });
}

export function scrollToFocused({ target }: { target: Element }): void {
  if (target.matches(":focus-visible")) scrollToRow(target);
}

export function keepFocusInOrder(list: string, keys: () => readonly (string | number)[]) {
  const order = createMemo(() => keys().join());
  createEffect(
    () => {
      order();
      return document.activeElement;
    },
    (focused) => {
      if (focused instanceof HTMLElement && focused.closest(list)) keepFocus(() => focused);
    },
  );
}
