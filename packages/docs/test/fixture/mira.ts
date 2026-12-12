/** @module mira */
import type * as Effect from "effect/Effect";

declare const run: <A, E = never>(...args: readonly unknown[]) => Effect.Effect<A, E>;

export type Query = string | { readonly id: number };
export type Aura = {
  readonly name: string;
  /** @deprecated since 1.2.0. Use {@link Aura.name} before removal in 2.0.0. */
  readonly label: string;
};
export type Target = { readonly name: string; readonly auras: readonly Aura[] };
export type KillOptions = { readonly retries?: number };
export type KillError = { readonly reason: "fled" | "timeout" };
/** @group World */
export type Signal =
  /** A door opened. */
  | {
      readonly type: "open";
      /** Which door. */
      readonly door: string;
    }
  | { readonly type: "close" };
/** @group World */
export type SignalType = Signal["type"];

declare const retreat: {
  (): Effect.Effect<boolean, KillError>;
  (query: Query): Effect.Effect<boolean, KillError>;
};
declare const surrender: {
  (): Effect.Effect<boolean, KillError | "refused">;
  (query: Query): Effect.Effect<boolean, "refused" | "cornered">;
};

export const Combat = {
  getTarget: () => run<Target | null>(),
  kill: (query: Query, { retries }: KillOptions = {}) => run<boolean, KillError>(retries === 0),
  waitFor: (type: SignalType) => run<Signal>(type),
  retreat,
  surrender,
};

const listCells = () => run<readonly string[]>();

export const World = {
  find: (query: Query) => run<boolean>(query),
  /** @deprecated since 1.2.0. Use {@link World.cells.list} before removal in 2.0.0. */
  listCells,
  cells: {
    list: listCells,
  },
  on: <const T extends SignalType>(type: T) => run<Extract<Signal, { readonly type: T }>>(type),
};
