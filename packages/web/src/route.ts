import { isAccountId, isSetupId, isTabId } from "./api.ts";
import type { MemberKey, Scope } from "./fleet.ts";

export type View = { kind: "overview"; scope: Scope } | { kind: "member"; key: MemberKey };

function decoded(raw: string): string | null {
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

export function parseView(hash: string): View {
  const [, kind = "", raw = ""] = /^#\/(setup|account|tab)\/(.+)$/.exec(hash) ?? [];
  const id = decoded(raw);
  if (id === null) return { kind: "overview", scope: { kind: "all" } };
  const number = Number(id);
  if (kind === "setup" && isSetupId(number)) {
    return { kind: "overview", scope: { kind: "setup", id: number } };
  }
  if (kind === "account" && isAccountId(id))
    return { kind: "member", key: { kind: "account", id } };
  if (kind === "tab" && isTabId(number))
    return { kind: "member", key: { kind: "tab", tabId: number } };
  return { kind: "overview", scope: { kind: "all" } };
}

export function hashOf(view: View): string {
  if (view.kind === "overview") {
    return view.scope.kind === "all" ? "#/" : `#/setup/${view.scope.id}`;
  }
  return view.key.kind === "account"
    ? `#/account/${encodeURIComponent(view.key.id)}`
    : `#/tab/${view.key.tabId}`;
}
