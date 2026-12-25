import * as Deferred from "effect/Deferred";
import * as Scope from "effect/Scope";

import { AbortController } from "./abort.ts";

export type ExitRequest = { readonly logout: boolean; readonly closeTab: boolean };

export const failed = Deferred.makeUnsafe<never, unknown>();

export const exiting: { request: ExitRequest | undefined } = { request: undefined };

export const exited = Deferred.makeUnsafe<void>();

export const stopping = new AbortController();

export const background = Scope.makeUnsafe("parallel");
