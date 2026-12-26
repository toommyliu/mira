import type { Entry, Library, ScriptId } from "./api.ts";
import { hasWords } from "./words.ts";

export const matchesScript = ({ name, folder, description, tags }: Entry, query: string) =>
  hasWords([name, folder, description, ...tags], query);

export function searchScripts(entries: readonly Entry[], query: string): Entry[] {
  return entries.filter((entry) => matchesScript(entry, query));
}

export function folders(entries: readonly Entry[]): { folder: string | null; entries: Entry[] }[] {
  const groups = new Map<string | null, Entry[]>();
  for (const entry of entries) {
    const group = groups.get(entry.folder);
    if (group === undefined) groups.set(entry.folder, [entry]);
    else group.push(entry);
  }
  return [...groups]
    .map(([folder, list]) => ({ folder, entries: list }))
    .toSorted((a, b) => Number(a.folder !== null) - Number(b.folder !== null));
}

export function lookalikeSources({ sources, entries }: Library): ReadonlyMap<ScriptId, string> {
  const spot = ({ folder, name }: Entry) => JSON.stringify([folder, name]);
  const owners = new Map<string, Set<Entry["source"]>>();
  for (const entry of entries) {
    const found = owners.get(spot(entry));
    if (found === undefined) owners.set(spot(entry), new Set([entry.source]));
    else found.add(entry.source);
  }
  const names = new Map<Entry["source"], string>(sources.map(({ id, name }) => [id, name]));
  return new Map(
    entries.flatMap((entry) => {
      const name = names.get(entry.source);
      const shared = (owners.get(spot(entry))?.size ?? 0) > 1;
      return shared && name !== undefined ? [[entry.id, name] as const] : [];
    }),
  );
}
