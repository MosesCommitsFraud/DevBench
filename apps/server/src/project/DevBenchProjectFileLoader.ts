import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";

import { DEVBENCH_PROJECT_FILE_NAME, type DevBenchProjectFile } from "@devbench/contracts";
import { DevBenchProjectFileFromJson } from "@devbench/shared/devbenchProjectFile";

const decodeDevBenchProjectFileJson = Schema.decodeEffect(DevBenchProjectFileFromJson);

export class DevBenchProjectFileLoadError extends Schema.TaggedError<DevBenchProjectFileLoadError>()(
  "DevBenchProjectFileLoadError",
  {
    operation: Schema.Literals(["read", "decode"]),
    workspaceRoot: Schema.String,
    filePath: Schema.String,
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Failed to ${this.operation} ${DEVBENCH_PROJECT_FILE_NAME} at ${this.filePath}.`;
  }
}

export class DevBenchProjectFileLoader extends Context.Service<
  DevBenchProjectFileLoader,
  {
    /** Never fails; missing/unreadable/invalid files return none, with warnings for invalid files. */
    readonly load: (workspaceRoot: string) => Effect.Effect<Option.Option<DevBenchProjectFile>>;
  }
>()("devbench/project/DevBenchProjectFileLoader") {}

const logDevBenchProjectFileLoadError = (error: DevBenchProjectFileLoadError) =>
  Effect.logWarning(error).pipe(
    Effect.annotateLogs({
      operation: error.operation,
      workspaceRoot: error.workspaceRoot,
      filePath: error.filePath,
      errorTag: error._tag,
    }),
  );

/** @public */
export const make = Effect.gen(function* () {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;

  const load: DevBenchProjectFileLoader["Service"]["load"] = Effect.fn(
    "DevBenchProjectFileLoader.load",
  )(function* (workspaceRoot) {
    const filePath = path.join(workspaceRoot, DEVBENCH_PROJECT_FILE_NAME);
    const raw = yield* fileSystem.readFileString(filePath).pipe(
      Effect.asSome,
      Effect.catchTags({
        PlatformError: (error) =>
          error.reason._tag === "NotFound"
            ? Effect.succeed(Option.none<string>())
            : logDevBenchProjectFileLoadError(
                new DevBenchProjectFileLoadError({
                  operation: "read",
                  workspaceRoot,
                  filePath,
                  cause: error,
                }),
              ).pipe(Effect.as(Option.none<string>())),
      }),
    );
    if (Option.isNone(raw)) {
      return Option.none<DevBenchProjectFile>();
    }
    return yield* decodeDevBenchProjectFileJson(raw.value).pipe(
      Effect.asSome,
      Effect.catchTags({
        SchemaError: (error) =>
          logDevBenchProjectFileLoadError(
            new DevBenchProjectFileLoadError({
              operation: "decode",
              workspaceRoot,
              filePath,
              cause: error,
            }),
          ).pipe(Effect.as(Option.none<DevBenchProjectFile>())),
      }),
    );
  });

  return DevBenchProjectFileLoader.of({ load });
});

export const layer = Layer.effect(DevBenchProjectFileLoader, make);
