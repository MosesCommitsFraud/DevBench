import type {
  ServerNpmRelease,
  ServerNpmReleaseError,
  ServerNpmReleaseInput,
} from "@devbench/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

/**
 * DevBench is not published to npm, so no registry lookup runs: every release is unknown there.
 * Updates come from the GitHub releases instead.
 */
export class NpmRelease extends Context.Service<
  NpmRelease,
  {
    readonly get: (
      input: ServerNpmReleaseInput,
    ) => Effect.Effect<ServerNpmRelease | null, ServerNpmReleaseError>;
  }
>()("devbench/cloud/npmRelease") {}

export const layer = Layer.succeed(
  NpmRelease,
  NpmRelease.of({
    get: Effect.fn("NpmRelease.get")(function* () {
      return yield* Effect.succeed(null);
    }),
  }),
);
