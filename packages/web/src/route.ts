import { isAccountId, isSetupId, isTabId } from "./api.ts";
import type { MemberKey, Scope } from "./fleet.ts";
import { type Aliases, accountAt } from "./redact.ts";

export type View =
  | { kind: "overview"; scope: Scope }
  | { kind: "setups" }
  | { kind: "member"; key: MemberKey };

export type Route = View | { kind: "alias"; number: number };

const overview = (): View => ({ kind: "overview", scope: { kind: "all" } });

function decoded(raw: string): string | null {
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

export function parseRoute(path: string, redacting: boolean): Route {
  if (path === "/setups") return { kind: "setups" };
  const [, kind = "", raw = ""] = /^\/(setup|account|tab)\/(.+)$/.exec(path) ?? [];
  const id = decoded(raw);
  if (id === null) return overview();
  if (kind === "account" && redacting && /^[1-9]\d*$/.test(id))
    return { kind: "alias", number: Number(id) };
  const setupId = id.toLowerCase();
  if (kind === "setup" && isSetupId(setupId))
    return { kind: "overview", scope: { kind: "setup", id: setupId } };
  if (kind === "account" && isAccountId(id))
    return { kind: "member", key: { kind: "account", id } };
  const number = Number(id);
  if (kind === "tab" && isTabId(number))
    return { kind: "member", key: { kind: "tab", tabId: number } };
  return overview();
}

export function viewOf(route: Route, aliases: Aliases): View {
  if (route.kind !== "alias") return route;
  const id = accountAt(aliases, route.number);
  return id === null ? overview() : { kind: "member", key: { kind: "account", id } };
}

export function pathOf(route: Route, aliases: Aliases | null): string {
  switch (route.kind) {
    case "setups":
      return "/setups";
    case "overview":
      return route.scope.kind === "all" ? "/" : `/setup/${route.scope.id}`;
    case "alias":
      return `/account/${route.number}`;
    case "member": {
      const { key } = route;
      if (key.kind === "tab") return `/tab/${key.tabId}`;
      if (aliases === null) return `/account/${encodeURIComponent(key.id)}`;
      const number = aliases.accounts.get(key.id);
      return number === undefined ? "/" : `/account/${number}`;
    }
  }
}
