import { readFileSync } from "node:fs";
import { join } from "node:path";

export const root = join(import.meta.dirname, "../..");

type Source = { file: string; text: string };
type Reply = { status: number; error?: string; names?: string[]; confirm?: string };
export type Answer = Reply | Reply[] | "unreachable" | "lost";

type Entry = {
  id: string;
  group: string;
  when: string;
  source: Source[];
};
export type AppToast = Entry & { contexts: string[]; raise: unknown[]; pose?: string };
export type WebToast = Entry & {
  contexts: ("web" | "web-phone")[];
  web: {
    at: string;
    press: string[];
    select?: string[];
    answer?: Answer;
    breaks?: "clipboard" | "files" | "storage";
    redact?: boolean;
    leave?: boolean;
  };
};
export type Gap = { id: string; text: string; source: Source; why: string };

export type Shot = {
  window: [width: number, height: number];
  cards: [left: number, top: number, width: number, height: number][];
  crop: [left: number, top: number, width: number, height: number];
};

type Catalog = {
  toasts: (AppToast | WebToast)[];
  gaps: Gap[];
  callSites: Record<string, number>;
};

export const catalog: Catalog = JSON.parse(
  readFileSync(join(import.meta.dirname, "catalog.json"), "utf8"),
);

export const isWeb = (toast: AppToast | WebToast): toast is WebToast => "web" in toast;
