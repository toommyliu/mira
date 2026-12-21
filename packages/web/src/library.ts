import type { Entry, Library } from "./api.ts";

export function matches(entry: Entry, query: string): boolean {
  const words = query
    .toLowerCase()
    .split(/\s+/)
    .filter((word) => word !== "");
  if (words.length === 0) return true;
  const text = [entry.name, entry.folder ?? "", entry.description ?? "", ...entry.tags]
    .join(" ")
    .toLowerCase();
  return words.every((word) => text.includes(word));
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
