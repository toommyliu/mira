import type { Entry, Library } from "./api.ts";
import type { Options } from "./select.tsx";
import { hasWords } from "./words.ts";

export function matches(entry: Entry, query: string): boolean {
  return hasWords([entry.name, entry.folder, entry.description, ...entry.tags], query);
}

export function sourceName(library: Library, id: number | null): string {
  const source = id === null ? undefined : library.sources.find((each) => each.id === id);
  return source?.name ?? "Built-in";
}

export function folders(entries: readonly Entry[]): { folder: string | null; entries: Entry[] }[] {
  const groups = new Map<string | null, Entry[]>();
  for (const entry of entries) {
    const group = groups.get(entry.folder);
    if (group === undefined) groups.set(entry.folder, [entry]);
    else group.push(entry);
  }
  return [...groups].map(([folder, list]) => ({ folder, entries: list }));
}

export function scriptOptions(entries: readonly Entry[]): Options {
  return folders(entries).flatMap((group): Options => {
    const items = group.entries.map((entry) => ({ value: entry.id, label: entry.name }));
    return group.folder === null ? items : [{ type: "group", label: group.folder, items }];
  });
}
