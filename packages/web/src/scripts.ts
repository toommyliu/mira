import {
  type Fetched,
  type Fleet,
  type Library,
  type Listing,
  type Token,
  scripts,
} from "./api.ts";

export type ScriptList = ReturnType<typeof createScriptList>;

export const listingOf = ({ instance, scriptsRevision }: Fleet) => `${instance}:${scriptsRevision}`;

export function createScriptList(token: Token) {
  let held: { of: string; listing: Listing } | null = null;
  let asking: { of: string; answer: Promise<Fetched<Library>> } | null = null;

  const ask = (of: string, lost: AbortSignal): Promise<Fetched<Library>> => {
    if (asking?.of === of) return asking.answer;
    const answer = scripts(token, held?.listing ?? null, lost).then((result) => {
      if (asking === mine) {
        asking = null;
        if (result.kind === "ok") held = { of, listing: result.value };
      }
      return result.kind === "ok" ? { ...result, value: result.value.library } : result;
    });
    const mine = { of, answer };
    asking = mine;
    return answer;
  };

  return {
    ask,
    held: (of: string) => (held?.of === of ? held.listing.library : null),
    preload(of: string, lost: AbortSignal) {
      if (held?.of !== of) void ask(of, lost);
    },
  };
}
