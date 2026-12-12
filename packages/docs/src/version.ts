import { join } from "node:path";

export type Version = { readonly label: string; readonly base: string };

export type ReleaseTarget = Version & { readonly ref: string };

export type NightlyBuild = { readonly version: string; readonly subjects: readonly string[] };

export type Unreleased = { readonly since: string; readonly builds: readonly NightlyBuild[] };

export type Build = {
  readonly source: string;
  readonly base: string;
  readonly versions: readonly Version[];
  readonly releases?: readonly ReleaseTarget[];
  readonly unreleased?: Unreleased;
};

export const BUILD_ENV = "MIRA_DOCS_BUILD";

export const nightlyBase = "/nightly/";

function parse(text: string | undefined): Build {
  if (text === undefined) {
    return { source: join(process.cwd(), "..", ".."), base: "/", versions: [] };
  }
  const build: Build = JSON.parse(text);
  if (!build.base.startsWith("/") || !build.base.endsWith("/")) {
    throw new Error(`${BUILD_ENV} has a base that isn't a /path/: ${build.base}`);
  }
  return build;
}

export const { source, base, versions, releases, unreleased } = parse(process.env[BUILD_ENV]);

export function url(path: string): string {
  return path.startsWith("/") ? `${base}${path.slice(1)}` : path;
}

export function unversioned(path: string): string {
  return path.startsWith(base) ? `/${path.slice(base.length)}` : path;
}
