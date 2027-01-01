import {
  type Account,
  type AccountId,
  type Fleet,
  type Row,
  type Setup,
  type SetupId,
  type TabId,
  isAccountId,
  isSetupId,
  isTabId,
} from "./api.ts";
import { reuse } from "./reuse.ts";

export const ALIASES_KEY = "mira.redact.aliases";
const REDACT = "mira.redact";

export function savedRedact(): boolean {
  try {
    return localStorage.getItem(REDACT) === "on";
  } catch {
    return false;
  }
}

export function chooseRedact(on: boolean): boolean {
  try {
    if (on) localStorage.setItem(REDACT, "on");
    else localStorage.removeItem(REDACT);
    return true;
  } catch {
    return false;
  }
}

export type Aliases = {
  readonly accounts: ReadonlyMap<AccountId, number>;
  readonly tabs: ReadonlyMap<TabId, number>;
  readonly setups: ReadonlyMap<SetupId, number>;
  readonly nextAccount: number;
  readonly nextSetup: number;
};

export const NO_ALIASES: Aliases = {
  accounts: new Map(),
  tabs: new Map(),
  setups: new Map(),
  nextAccount: 1,
  nextSetup: 1,
};

function positiveInt(value: unknown): number | null {
  return typeof value === "number" && Number.isInteger(value) && value >= 1 ? value : null;
}

function readEntries<K>(raw: unknown, check: (key: unknown) => key is K): Map<K, number> {
  const map = new Map<K, number>();
  if (!Array.isArray(raw)) return map;
  for (const item of raw) {
    if (!Array.isArray(item) || item.length !== 2) continue;
    const [key, value] = item;
    const number = positiveInt(value);
    if (check(key) && number !== null) map.set(key, number);
  }
  return map;
}

export function savedAliasInstance(): string | null {
  try {
    const raw = localStorage.getItem(ALIASES_KEY);
    if (raw === null) return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return null;
    const { instance } = parsed as Record<string, unknown>;
    return typeof instance === "string" ? instance : null;
  } catch {
    return null;
  }
}

let lastRead: { raw: string; instance: string; aliases: Aliases | null } | null = null;

export function savedAliases(instance: string): Aliases | null {
  let raw: string | null;
  try {
    raw = localStorage.getItem(ALIASES_KEY);
  } catch {
    return null;
  }
  if (raw === null) return null;
  if (lastRead?.raw !== raw || lastRead.instance !== instance)
    lastRead = { raw, instance, aliases: parseAliases(raw, instance) };
  return lastRead.aliases;
}

function parseAliases(raw: string, instance: string): Aliases | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return null;
    const record = parsed as Record<string, unknown>;
    if (record.instance !== instance) return null;
    const accounts = readEntries(
      record.accounts,
      (key): key is AccountId => typeof key === "string" && isAccountId(key),
    );
    const tabs = readEntries(
      record.tabs,
      (key): key is TabId => typeof key === "number" && isTabId(key),
    );
    const setups = readEntries(
      record.setups,
      (key): key is SetupId => typeof key === "string" && isSetupId(key),
    );
    const maxAccount = Math.max(0, ...accounts.values(), ...tabs.values());
    const maxSetup = Math.max(0, ...setups.values());
    const nextAccount = Math.max(positiveInt(record.nextAccount) ?? 1, maxAccount + 1);
    const nextSetup = Math.max(positiveInt(record.nextSetup) ?? 1, maxSetup + 1);
    return { accounts, tabs, setups, nextAccount, nextSetup };
  } catch {
    return null;
  }
}

function mergeMap<K>(
  shared: ReadonlyMap<K, number>,
  local: ReadonlyMap<K, number>,
  usedNumbers: Set<number>,
): { map: ReadonlyMap<K, number>; changed: boolean } {
  let merged: Map<K, number> | null = null;
  for (const [key, value] of local) {
    if (shared.has(key) || usedNumbers.has(value)) continue;
    merged ??= new Map(shared);
    merged.set(key, value);
    usedNumbers.add(value);
  }
  return merged === null ? { map: shared, changed: false } : { map: merged, changed: true };
}

export function mergeAliases(local: Aliases, shared: Aliases | null): Aliases {
  if (shared === null) return local;
  const usedAccounts = new Set<number>([...shared.accounts.values(), ...shared.tabs.values()]);
  const accounts = mergeMap(shared.accounts, local.accounts, usedAccounts);
  const tabs = mergeMap(shared.tabs, local.tabs, usedAccounts);
  const usedSetups = new Set<number>(shared.setups.values());
  const setups = mergeMap(shared.setups, local.setups, usedSetups);
  const maxAccount = Math.max(0, ...accounts.map.values(), ...tabs.map.values());
  const maxSetup = Math.max(0, ...setups.map.values());
  const nextAccount = Math.max(local.nextAccount, shared.nextAccount, maxAccount + 1);
  const nextSetup = Math.max(local.nextSetup, shared.nextSetup, maxSetup + 1);
  if (
    !accounts.changed &&
    !tabs.changed &&
    !setups.changed &&
    nextAccount === shared.nextAccount &&
    nextSetup === shared.nextSetup
  ) {
    return shared;
  }
  return {
    accounts: accounts.map,
    tabs: tabs.map,
    setups: setups.map,
    nextAccount,
    nextSetup,
  };
}

export function saveAliases(instance: string, aliases: Aliases): void {
  try {
    localStorage.setItem(
      ALIASES_KEY,
      JSON.stringify({
        instance,
        accounts: [...aliases.accounts],
        tabs: [...aliases.tabs],
        setups: [...aliases.setups],
        nextAccount: aliases.nextAccount,
        nextSetup: aliases.nextSetup,
      }),
    );
  } catch {}
}

function numbered<K>(
  known: ReadonlyMap<K, number>,
  ids: readonly K[],
  first: number,
): { map: ReadonlyMap<K, number>; next: number } {
  const fresh = [...new Set(ids)].filter((id) => !known.has(id));
  if (fresh.length === 0) return { map: known, next: first };
  return {
    map: new Map([...known, ...fresh.map((id, at): [K, number] => [id, first + at])]),
    next: first + fresh.length,
  };
}

export function learn(aliases: Aliases, fleet: Fleet): Aliases {
  const accounts = numbered(
    aliases.accounts,
    fleet.accounts.map((account) => account.id),
    aliases.nextAccount,
  );
  const tabs = numbered(
    aliases.tabs,
    fleet.tabs.flatMap((row) => (row.tabId === null ? [] : [row.tabId])),
    accounts.next,
  );
  const setups = numbered(
    aliases.setups,
    fleet.setups.map((setup) => setup.id),
    aliases.nextSetup,
  );
  return accounts.map === aliases.accounts &&
    tabs.map === aliases.tabs &&
    setups.map === aliases.setups &&
    tabs.next === aliases.nextAccount &&
    setups.next === aliases.nextSetup
    ? aliases
    : {
        accounts: accounts.map,
        tabs: tabs.map,
        setups: setups.map,
        nextAccount: tabs.next,
        nextSetup: setups.next,
      };
}

export function accountAt(aliases: Aliases, number: number): AccountId | null {
  for (const [id, at] of aliases.accounts) if (at === number) return id;
  return null;
}

const alias = (label: string, number: number | undefined) =>
  number === undefined ? label : `${label} ${number}`;

export function mapName(area: string): string {
  return /^(.+)-\d+$/.exec(area)?.[1] ?? area;
}

function hidden<T extends Row>(row: T, name: string | null): T {
  const { place, script } = row;
  return {
    ...row,
    title: name,
    setup: null,
    script: script === null ? null : { ...script, activity: null },
    place:
      place === null ? null : { ...place, area: place.area === null ? null : mapName(place.area) },
  };
}

const redactor = reuse((aliases: Aliases) => ({
  account: reuse((account: Account): Account => {
    const name = alias("Account", aliases.accounts.get(account.id));
    return { ...hidden(account, name), name, username: name };
  }),
  tab: reuse((row: Row) =>
    hidden(row, row.tabId === null ? null : alias("Account", aliases.tabs.get(row.tabId))),
  ),
  setup: reuse((setup: Setup): Setup => ({
    ...setup,
    name: alias("Setup", aliases.setups.get(setup.id)),
  })),
}));

export function redacted(fleet: Fleet, aliases: Aliases): Fleet {
  const { account, tab, setup } = redactor(aliases);
  return {
    ...fleet,
    accounts: fleet.accounts.map(account),
    tabs: fleet.tabs.map(tab),
    setups: fleet.setups.map(setup),
  };
}
