import * as NetService from "@devbench/shared/Net";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as SynchronizedRef from "effect/SynchronizedRef";
import { HttpClient } from "effect/http";
import { ChildProcessSpawner } from "effect/process";

import * as DesktopBackendManager from "./DesktopBackendManager.ts";
import * as DesktopObservability from "./DesktopObservability.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";

export type BackendInstanceId = DesktopBackendManager.BackendInstanceId;
export type DesktopBackendInstance = DesktopBackendManager.DesktopBackendInstance;
export type BackendInstanceSpec = DesktopBackendManager.BackendInstanceSpec;

export class DesktopBackendPoolInstanceAlreadyRegisteredError extends Schema.TaggedError<DesktopBackendPoolInstanceAlreadyRegisteredError>()(
  "DesktopBackendPoolInstanceAlreadyRegisteredError",
  {
    id: Schema.String,
  },
) {
  override get message() {
    return `Backend instance "${this.id}" is already registered in the pool.`;
  }
}

export class DesktopBackendPoolCannotUnregisterPrimaryError extends Schema.TaggedError<DesktopBackendPoolCannotUnregisterPrimaryError>()(
  "DesktopBackendPoolCannotUnregisterPrimaryError",
  {},
) {
  override get message() {
    return "Refusing to unregister the primary backend from the pool.";
  }
}

/** The backends a shell runs besides, or instead of, its own primary. */
export class DesktopBackendRegistry extends Context.Service<
  DesktopBackendRegistry,
  {
    readonly get: (id: BackendInstanceId) => Effect.Effect<Option.Option<DesktopBackendInstance>>;
    readonly list: Effect.Effect<readonly DesktopBackendInstance[]>;
    readonly register: (
      spec: BackendInstanceSpec,
    ) => Effect.Effect<DesktopBackendInstance, DesktopBackendPoolInstanceAlreadyRegisteredError>;
    readonly unregister: (
      id: BackendInstanceId,
    ) => Effect.Effect<void, DesktopBackendPoolCannotUnregisterPrimaryError>;
  }
>()("@devbench/desktop-core/DesktopBackendRegistry") {}

export type BackendInstanceFactoryRequirements =
  | FileSystem.FileSystem
  | ChildProcessSpawner.ChildProcessSpawner
  | HttpClient.HttpClient
  | NetService.NetService
  | DesktopObservability.DesktopBackendOutputLogFactory
  | DesktopBackendManager.DesktopBackendChannels
  | DesktopWslEnvironment.DesktopWslEnvironment;

interface ActiveRegisteredInstance {
  readonly _tag: "Active";
  readonly instance: DesktopBackendInstance;
  readonly scope: Option.Option<Scope.Closeable>;
}

interface ClosingRegisteredInstance {
  readonly _tag: "Closing";
  readonly done: Deferred.Deferred<void>;
}

type RegisteredInstance = ActiveRegisteredInstance | ClosingRegisteredInstance;

type RegisterAction =
  | { readonly _tag: "Registered"; readonly instance: DesktopBackendInstance }
  | { readonly _tag: "Wait"; readonly done: Deferred.Deferred<void> };

type UnregisterAction =
  | { readonly _tag: "Absent" }
  | { readonly _tag: "Wait"; readonly done: Deferred.Deferred<void> }
  | { readonly _tag: "Close"; readonly entry: ActiveRegisteredInstance };

/**
 * Registered instances live in scopes forked from the caller's, so closing that scope runs their
 * stop finalizers. `pinned` instances (the primary) are listed but never unregistered.
 */
export const make = Effect.fn("DesktopBackendRegistry.make")(function* (
  options: { readonly pinned?: ReadonlyArray<DesktopBackendInstance> } = {},
) {
  const layerScope = yield* Scope.Scope;
  const factoryContext = yield* Effect.context<BackendInstanceFactoryRequirements>();
  const pinned = new Set((options.pinned ?? []).map((instance) => instance.id));

  const instancesRef = yield* SynchronizedRef.make<
    ReadonlyMap<BackendInstanceId, RegisteredInstance>
  >(
    new Map(
      (options.pinned ?? []).map((instance) => [
        instance.id,
        { _tag: "Active", instance, scope: Option.none() } as const,
      ]),
    ),
  );

  const register: DesktopBackendRegistry["Service"]["register"] = (spec) =>
    Effect.suspend(() =>
      SynchronizedRef.modifyEffect(
        instancesRef,
        (
          current,
        ): Effect.Effect<
          readonly [RegisterAction, ReadonlyMap<BackendInstanceId, RegisteredInstance>],
          DesktopBackendPoolInstanceAlreadyRegisteredError
        > => {
          const existing = current.get(spec.id);
          if (existing?._tag === "Active") {
            return Effect.fail(
              new DesktopBackendPoolInstanceAlreadyRegisteredError({ id: spec.id }),
            );
          }
          if (existing?._tag === "Closing") {
            return Effect.succeed([
              { _tag: "Wait", done: existing.done } as const,
              current,
            ] as const);
          }
          return Effect.gen(function* () {
            // Provide the child Scope last so the captured pool Scope cannot shadow it and orphan stop/restart finalizers.
            const instanceScope = yield* Scope.fork(layerScope, "sequential");
            const instance = yield* DesktopBackendManager.makeBackendInstance(spec).pipe(
              Scope.provide(instanceScope),
              Effect.provide(factoryContext),
            );
            const next = new Map(current);
            next.set(spec.id, {
              _tag: "Active",
              instance,
              scope: Option.some(instanceScope),
            });
            return [
              { _tag: "Registered", instance } as const,
              next as ReadonlyMap<BackendInstanceId, RegisteredInstance>,
            ] as const;
          });
        },
      ).pipe(
        Effect.flatMap((result) =>
          result._tag === "Registered"
            ? Effect.succeed(result.instance)
            : Deferred.await(result.done).pipe(Effect.andThen(register(spec))),
        ),
      ),
    );

  const unregister: DesktopBackendRegistry["Service"]["unregister"] = Effect.fn(
    "DesktopBackendRegistry.unregister",
  )(function* (id) {
    if (pinned.has(id)) {
      return yield* new DesktopBackendPoolCannotUnregisterPrimaryError();
    }
    const done = yield* Deferred.make<void>();
    const action = yield* SynchronizedRef.modifyEffect(
      instancesRef,
      (
        current,
      ): Effect.Effect<
        readonly [UnregisterAction, ReadonlyMap<BackendInstanceId, RegisteredInstance>]
      > => {
        const entry = current.get(id);
        if (entry === undefined) {
          return Effect.succeed([{ _tag: "Absent" } as const, current] as const);
        }
        if (entry._tag === "Closing") {
          return Effect.succeed([{ _tag: "Wait", done: entry.done } as const, current] as const);
        }
        const next = new Map(current);
        next.set(id, { _tag: "Closing", done });
        return Effect.succeed([
          { _tag: "Close", entry } as const,
          next as ReadonlyMap<BackendInstanceId, RegisteredInstance>,
        ] as const);
      },
    );

    if (action._tag === "Absent") return;
    if (action._tag === "Wait") {
      yield* Deferred.await(action.done);
      return;
    }

    const finish = SynchronizedRef.modifyEffect(instancesRef, (current) => {
      const closing = current.get(id);
      if (closing?._tag !== "Closing" || closing.done !== done) {
        return Effect.succeed([undefined, current] as const);
      }
      const next = new Map(current);
      next.delete(id);
      return Effect.succeed([
        undefined,
        next as ReadonlyMap<BackendInstanceId, RegisteredInstance>,
      ] as const);
    }).pipe(Effect.andThen(Deferred.succeed(done, undefined)), Effect.asVoid);
    yield* Option.match(action.entry.scope, {
      onNone: () => Effect.void,
      onSome: (scope) => Scope.close(scope, Exit.void).pipe(Effect.ignore),
    }).pipe(Effect.ensuring(finish));
  });

  return DesktopBackendRegistry.of({
    get: Effect.fn("DesktopBackendRegistry.get")(function (id) {
      return SynchronizedRef.get(instancesRef).pipe(
        Effect.map((instances) => {
          const entry = instances.get(id);
          return entry?._tag === "Active" ? Option.some(entry.instance) : Option.none();
        }),
      );
    }),
    list: SynchronizedRef.get(instancesRef).pipe(
      Effect.map((instances) =>
        Array.from(instances.values()).flatMap((entry) =>
          entry._tag === "Active" ? [entry.instance] : [],
        ),
      ),
    ),
    register,
    unregister,
  });
});
