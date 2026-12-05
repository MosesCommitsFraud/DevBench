// @effect-diagnostics nodeBuiltinImport:off -- The SSH onboarding claims listen on an EventEmitter page.
import * as NodeEvents from "node:events";

import {
  DesktopServerExposureModeSchema,
  DesktopUpdateChannelSchema,
  PickFolderOptionsSchema,
  DesktopSshBearerBootstrapInputSchema,
  DesktopSshBearerRequestInputSchema,
  DesktopSshEnvironmentEnsureInputSchema,
  DesktopSshEnvironmentTargetSchema,
  DesktopSshHttpBaseUrlInputSchema,
  DesktopSshPasswordPromptCancelledType,
  DesktopSshPasswordPromptResolutionInputSchema,
  EDITORS,
  REMOTE_CAPABLE_EDITOR_IDS,
} from "@devbench/contracts";
import { bootstrapRemoteBearerSession } from "@devbench/client-runtime/authorization";
import {
  cancelCodexAuthCallback,
  CodexAuthCallbackError,
  receiveCodexAuthCallback,
} from "@devbench/shared/codexAuthCallback";
import { resolveEditorCommand } from "@devbench/shared/editor";
import * as HostProcess from "@devbench/shared/HostProcess";
import * as Cause from "effect/Cause";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stdio from "effect/Stdio";
import * as Stream from "effect/Stream";
import * as FileSystem from "effect/FileSystem";
import type * as HttpClient from "effect/http/HttpClient";
import type * as Path from "effect/Path";
import type * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";

import * as DesktopAppSettings from "./DesktopAppSettings.ts";
import * as DesktopBackendManager from "./DesktopBackendManager.ts";
import * as DesktopBackendRegistry from "./DesktopBackendRegistry.ts";
import * as DesktopCliCommand from "./DesktopCliCommand.ts";
import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import {
  encodeOutbound,
  parseInboundLine,
  type HostOutboundMessage,
} from "./DesktopHostProtocol.ts";
import * as DesktopServerExposure from "./DesktopServerExposure.ts";
import * as DesktopSshEnvironment from "./DesktopSshEnvironment.ts";
import * as DesktopSshPasswordPrompts from "./DesktopSshPasswordPrompts.ts";
import * as DesktopLocalBackends from "./DesktopLocalBackends.ts";
import * as DesktopSshRequests from "./DesktopSshRequests.ts";
import * as DesktopWslBackend from "./DesktopWslBackend.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";
import * as DesktopWslLaunch from "./DesktopWslLaunch.ts";
import * as DesktopWslPrimary from "./DesktopWslPrimary.ts";
import * as DesktopWslState from "./DesktopWslState.ts";
import * as SshOnboardingClaims from "./SshOnboardingClaims.ts";
import { extractDistroFromUncPath } from "./wslPathParsing.ts";

/** What the host asks of the shell that started it. */
export type ShellMethod =
  | "openExternal"
  | "revealWindow"
  | "restartServer"
  | "relaunch"
  | "writeConnectionCatalog";

/** Events the shell passes on to the app's page. */
export const SSH_PASSWORD_PROMPT_EVENT = "ssh.passwordPrompt";
export const SSH_PASSWORD_PROMPT_SETTLED_EVENT = "ssh.passwordPromptSettled";
/** The local environments besides the shell's own primary, whenever one starts, stops or is ready. */
export const LOCAL_ENVIRONMENTS_EVENT = "localEnvironments.changed";
/** The WSL primary of a WSL-only launch: starting, ready (with its bootstrap) or failed. */
export const WSL_PRIMARY_EVENT = "wslPrimary.changed";

export class DesktopShellCallError extends Schema.TaggedError<DesktopShellCallError>()(
  "DesktopShellCallError",
  { method: Schema.String, message: Schema.String },
) {}

export class DesktopHostRequestError extends Schema.TaggedError<DesktopHostRequestError>()(
  "DesktopHostRequestError",
  { message: Schema.String },
) {}

export class DesktopShell extends Context.Service<
  DesktopShell,
  {
    readonly call: (
      method: ShellMethod,
      params?: unknown,
    ) => Effect.Effect<unknown, DesktopShellCallError>;
    readonly emit: (event: string, payload: unknown) => Effect.Effect<void>;
  }
>()("@devbench/desktop-core/DesktopHost/DesktopShell") {}

const invalidRequest = () => new DesktopHostRequestError({ message: "Invalid request." });

const decode =
  <S extends Schema.Top & { readonly DecodingServices: never }>(schema: S) =>
  (params: unknown) =>
    Schema.decodeUnknownEffect(schema)(params).pipe(Effect.mapError(invalidRequest));

const ProviderAuthRequest = Schema.String.check(Schema.isMaxLength(16_384));
const TailscaleServeInput = Schema.Struct({
  enabled: Schema.Boolean,
  port: Schema.optionalKey(Schema.Number),
});
const CatalogWithClaim = Schema.Struct({ catalog: Schema.String, claim: Schema.String });
const StartInput = Schema.Struct({
  port: Schema.Number,
  /** The launch runs its primary in WSL if the settings still ask for it and WSL is there. */
  wslPrimary: Schema.optionalKey(Schema.Boolean),
});
const BackendPathInput = Schema.Struct({ backendId: Schema.String, path: Schema.String });
const WslPathInput = Schema.Struct({ targetEnvironmentId: Schema.String, path: Schema.String });
const WslPickFolderInput = Schema.Struct({
  targetEnvironmentId: Schema.String,
  options: Schema.optionalKey(PickFolderOptionsSchema),
});

export type DesktopHostServices =
  | DesktopAppSettings.DesktopAppSettings
  | DesktopBackendRegistry.DesktopBackendRegistry
  | DesktopCliCommand.DesktopCliCommand
  | DesktopEnvironment.DesktopEnvironment
  | DesktopServerExposure.DesktopServerExposure
  | DesktopShell
  | DesktopSshEnvironment.DesktopSshEnvironment
  | DesktopSshPasswordPrompts.DesktopSshPasswordPrompts
  | DesktopWslBackend.DesktopWslBackend
  | DesktopWslEnvironment.DesktopWslEnvironment
  | DesktopWslLaunch.DesktopWslLaunch
  | DesktopWslPrimary.DesktopWslPrimary;

type Method = (params: unknown) => Effect.Effect<unknown, Error>;

/** The page the shell shows. Its SSH onboarding claims end when it reloads or navigates away. */
const makePage = (): SshOnboardingClaims.Renderer & NodeEvents.EventEmitter =>
  Object.assign(new NodeEvents.EventEmitter(), { isDestroyed: () => false });

/**
 * The methods a shell may call. `shell.*` methods are for the shell itself; the shell decides
 * which of the others its page may call.
 */
export const makeHostMethods = Effect.gen(function* () {
  const appSettings = yield* DesktopAppSettings.DesktopAppSettings;
  const cliCommand = yield* DesktopCliCommand.DesktopCliCommand;
  const exposure = yield* DesktopServerExposure.DesktopServerExposure;
  const shell = yield* DesktopShell;
  const ssh = yield* DesktopSshEnvironment.DesktopSshEnvironment;
  const prompts = yield* DesktopSshPasswordPrompts.DesktopSshPasswordPrompts;
  const wslBackend = yield* DesktopWslBackend.DesktopWslBackend;
  const backends = yield* DesktopBackendRegistry.DesktopBackendRegistry;
  const wslLaunch = yield* DesktopWslLaunch.DesktopWslLaunch;
  const wslPrimary = yield* DesktopWslPrimary.DesktopWslPrimary;
  const environment = yield* DesktopEnvironment.DesktopEnvironment;
  const context = yield* Effect.context<
    | DesktopHostServices
    | HttpClient.HttpClient
    | ChildProcessSpawner.ChildProcessSpawner
    | FileSystem.FileSystem
    | Path.Path
  >();
  const runPromise = Effect.runPromiseWith(context);
  const page = makePage();
  // Until loaded, the settings are the defaults, and the first change would write over the file.
  yield* appSettings.load;

  const wslState = DesktopWslState.readWslState(wslBackend.lastPreflightError).pipe(
    Effect.provide(context),
  );
  const reconcileWsl = wslBackend.reconcile.pipe(Effect.andThen(wslState));
  // `wsl:default` follows the distro chosen in Settings, as the server does.
  const distroOfEnvironment = (environmentId: string) =>
    appSettings.get.pipe(
      Effect.map(
        (settings) =>
          DesktopLocalBackends.wslDistroOfEnvironmentId(environmentId) ?? settings.wslDistro,
      ),
    );

  const localEnvironments = Effect.gen(function* () {
    return yield* DesktopLocalBackends.describeBootstraps(
      yield* backends.list,
      wslLaunch.currentBootstrapToken,
    );
  });
  const emitLocalEnvironments = localEnvironments.pipe(
    Effect.flatMap((list) => shell.emit(LOCAL_ENVIRONMENTS_EVENT, list)),
  );
  // The page reads its local environments synchronously, so the shell keeps a copy current there.
  yield* wslBackend.changes.pipe(
    Stream.runForEach(() => emitLocalEnvironments),
    Effect.forkScoped,
  );

  const primaryInstance = backends.get(DesktopBackendManager.PRIMARY_INSTANCE_ID);
  // The shell waits on this to show the page, and moves the page when the server's address moves.
  const wslPrimaryState = Effect.gen(function* () {
    const failure = yield* wslPrimary.failure;
    if (Option.isSome(failure)) return { status: "failed", ...failure.value };
    const instance = yield* primaryInstance;
    if (Option.isNone(instance)) return { status: "starting" };
    const [bootstrap] = yield* DesktopLocalBackends.describeBootstraps(
      [instance.value],
      wslLaunch.currentBootstrapToken,
    );
    const ready = (yield* instance.value.snapshot).ready;
    return ready && bootstrap?.bootstrapToken !== undefined
      ? { status: "ready", bootstrap }
      : { status: "starting" };
  });
  yield* wslPrimary.changes.pipe(
    Stream.runForEach(() =>
      wslPrimaryState.pipe(
        Effect.flatMap((state) => shell.emit(WSL_PRIMARY_EVENT, state)),
        Effect.andThen(emitLocalEnvironments),
      ),
    ),
    Effect.forkScoped,
  );

  // Turning WSL-only mode on or off moves the primary, which the page reads when it loads.
  const relaunchIfPrimaryMoved = Effect.fn("desktop.host.relaunchIfPrimaryMoved")(function* (
    wasWslPrimary: boolean,
  ) {
    const settings = yield* appSettings.get;
    const isWslPrimary = settings.wslOnly && settings.wslBackendEnabled;
    if (wasWslPrimary !== isWslPrimary) yield* shell.call("relaunch").pipe(Effect.ignore);
    else yield* wslBackend.reconcile;
    return yield* wslState;
  });
  const wslPrimaryNow = appSettings.get.pipe(
    Effect.map((settings) => settings.wslOnly && settings.wslBackendEnabled),
  );

  const restartServerIfNeeded = Effect.fn("desktop.host.restartServerIfNeeded")(function* (
    change: DesktopServerExposure.DesktopServerExposureChange,
  ) {
    if (!change.requiresRelaunch) return change.state;
    const config = yield* exposure.backendConfig;
    yield* shell.call("restartServer", {
      bindHost: config.bindHost,
      tailscaleServeEnabled: config.tailscaleServeEnabled,
      tailscaleServePort: config.tailscaleServePort,
    });
    return change.state;
  });

  const methods: Record<string, Method> = {
    "shell.start": Effect.fn("desktop.host.shell.start")(function* (params: unknown) {
      const input = yield* decode(StartInput)(params);
      yield* exposure.configureFromSettings({ port: input.port });
      const config = yield* exposure.backendConfig;
      const settings = yield* appSettings.get;
      // A fresh install puts the command on PATH once; removing it in Settings sticks.
      yield* cliCommand.installOnFirstLaunch.pipe(Effect.forkDetach);
      const runsWslPrimary = input.wslPrimary === true && (yield* wslPrimary.requested);
      // Either backend takes the next free port after the page's.
      yield* (runsWslPrimary ? wslPrimary.start : wslBackend.reconcile).pipe(Effect.forkDetach);
      return {
        bindHost: config.bindHost,
        tailscaleServeEnabled: config.tailscaleServeEnabled,
        tailscaleServePort: config.tailscaleServePort,
        localEnvironmentEnabled: settings.localEnvironmentEnabled,
        wslPrimary: runsWslPrimary,
      };
    }),
    "shell.wslPrimaryState": () => wslPrimaryState,
    // The page's session with a WSL primary, as the shell's own server hands out for Windows.
    "shell.primaryBearerToken": Effect.fn("desktop.host.shell.primaryBearerToken")(function* () {
      const instance = yield* primaryInstance;
      const config = Option.isSome(instance) ? yield* instance.value.currentConfig : Option.none();
      if (Option.isNone(config)) {
        return yield* new DesktopHostRequestError({ message: "The WSL server is not running." });
      }
      const result = yield* bootstrapRemoteBearerSession({
        httpBaseUrl: config.value.httpBaseUrl.href,
        credential: yield* wslLaunch.currentBootstrapToken,
        clientMetadata: { label: "DevBench Desktop", deviceType: "desktop" },
      }).pipe(
        Effect.mapError(
          (error) =>
            new DesktopHostRequestError({ message: `The WSL server refused: ${error.message}` }),
        ),
        Effect.provide(context),
      );
      return result.access_token;
    }),
    // The shell's updater follows the saved track; it saves a new one here with the settings.
    "shell.setUpdateChannel": (params) =>
      decode(DesktopUpdateChannelSchema)(params).pipe(
        Effect.flatMap((channel) => appSettings.setUpdateChannel(channel)),
        Effect.asVoid,
      ),
    "shell.pageLoaded": () =>
      Effect.sync(() => {
        page.emit("did-navigate");
      }),

    "ssh.discoverHosts": () => ssh.discoverHosts(),
    "ssh.resolveHost": (params) =>
      decode(Schema.String)(params).pipe(Effect.flatMap((alias) => ssh.resolveHost(alias))),
    "ssh.ensureEnvironment": Effect.fn("desktop.host.ssh.ensureEnvironment")(function* (
      params: unknown,
    ) {
      const { target, options } = yield* decode(DesktopSshEnvironmentEnsureInputSchema)(params);
      const document =
        options?.claimTunnel === true ? SshOnboardingClaims.watchDocument(page) : undefined;
      return yield* ssh.ensureEnvironment(target, options).pipe(
        Effect.tap((bootstrap) => {
          const token = bootstrap.tunnelClaim;
          if (token === undefined) return Effect.void;
          const finish = (retain: boolean) => ssh.finishTunnelClaim(token, retain);
          return document === undefined
            ? finish(false)
            : SshOnboardingClaims.track(page, document, token, finish);
        }),
        Effect.catchIf(DesktopSshEnvironment.isDesktopSshPasswordPromptCancellation, (error) =>
          Effect.succeed({
            type: DesktopSshPasswordPromptCancelledType,
            message: error.message,
          }),
        ),
      );
    }),
    "ssh.releaseTunnelClaim": (params) =>
      decode(Schema.String)(params).pipe(
        Effect.flatMap((claim) => SshOnboardingClaims.finish(page, claim)),
      ),
    "ssh.disconnectEnvironment": (params) =>
      decode(DesktopSshEnvironmentTargetSchema)(params).pipe(
        Effect.flatMap((target) => ssh.disconnectEnvironment(target)),
      ),
    "ssh.fetchEnvironmentDescriptor": (params) =>
      decode(DesktopSshHttpBaseUrlInputSchema)(params).pipe(
        Effect.flatMap(({ httpBaseUrl }) =>
          DesktopSshRequests.fetchSshEnvironmentDescriptor(httpBaseUrl),
        ),
        Effect.provide(context),
      ),
    "ssh.bootstrapBearerSession": (params) =>
      decode(DesktopSshBearerBootstrapInputSchema)(params).pipe(
        Effect.flatMap(DesktopSshRequests.bootstrapSshBearerSession),
        Effect.provide(context),
      ),
    "ssh.fetchSessionState": (params) =>
      decode(DesktopSshBearerRequestInputSchema)(params).pipe(
        Effect.flatMap(DesktopSshRequests.fetchSshSessionState),
        Effect.provide(context),
      ),
    "ssh.resolvePasswordPrompt": (params) =>
      decode(DesktopSshPasswordPromptResolutionInputSchema)(params).pipe(
        Effect.flatMap((input) => prompts.resolve(input)),
      ),
    "connectionCatalog.saveWithClaim": Effect.fn("desktop.host.connectionCatalog.saveWithClaim")(
      function* (params: unknown) {
        const { catalog, claim } = yield* decode(CatalogWithClaim)(params);
        return yield* SshOnboardingClaims.save(
          page,
          claim,
          shell
            .call("writeConnectionCatalog", { catalog })
            .pipe(Effect.map((written) => written === true)),
        );
      },
    ),

    "wsl.getState": () => wslState,
    "wsl.setBackendEnabled": Effect.fn("desktop.host.wsl.setBackendEnabled")(function* (
      params: unknown,
    ) {
      const enabled = yield* decode(Schema.Boolean)(params);
      const wasWslPrimary = yield* wslPrimaryNow;
      yield* enabled ? appSettings.setWslBackendEnabled(true) : appSettings.applyWslWindowsFallback;
      return yield* relaunchIfPrimaryMoved(wasWslPrimary);
    }),
    "wsl.setDistro": Effect.fn("desktop.host.wsl.setDistro")(function* (params: unknown) {
      const distro = yield* decode(Schema.NullOr(Schema.String))(params);
      const change = yield* appSettings.setWslDistro(distro);
      // A WSL primary picks its distro when it starts.
      if (change.changed && (yield* wslPrimaryNow)) {
        yield* shell.call("relaunch").pipe(Effect.ignore);
        return yield* wslState;
      }
      return yield* reconcileWsl;
    }),
    "wsl.setOnly": Effect.fn("desktop.host.wsl.setOnly")(function* (params: unknown) {
      const enabled = yield* decode(Schema.Boolean)(params);
      const wasWslPrimary = yield* wslPrimaryNow;
      yield* appSettings.setWslOnly(enabled);
      return yield* relaunchIfPrimaryMoved(wasWslPrimary);
    }),
    "wsl.pickFolderDefaultPath": Effect.fn("desktop.host.wsl.pickFolderDefaultPath")(function* (
      params: unknown,
    ) {
      const { targetEnvironmentId, options } = yield* decode(WslPickFolderInput)(params);
      const distro = yield* distroOfEnvironment(targetEnvironmentId);
      return yield* DesktopLocalBackends.wslPickFolderDefaultPath(distro, options);
    }, Effect.provide(context)),
    "wsl.toLinuxPath": Effect.fn("desktop.host.wsl.toLinuxPath")(function* (params: unknown) {
      const { targetEnvironmentId, path } = yield* decode(WslPathInput)(params);
      // Only the target's running distro can take a Linux path. A folder in another distro's share
      // stays a Windows path, so the page routes it to that distro's environment.
      if (extractDistroFromUncPath(path) !== null) {
        return yield* DesktopLocalBackends.toBackendPath(
          yield* backends.get(DesktopBackendManager.BackendInstanceId(targetEnvironmentId)),
          path,
        );
      }
      const distro = yield* distroOfEnvironment(targetEnvironmentId);
      return Option.getOrNull(yield* DesktopLocalBackends.windowsPathToWsl(distro, path));
    }, Effect.provide(context)),

    "localEnvironments.list": () => localEnvironments,
    "localEnvironments.toBackendPath": Effect.fn("desktop.host.localEnvironments.toBackendPath")(
      function* (params: unknown) {
        const { backendId, path } = yield* decode(BackendPathInput)(params);
        return yield* DesktopLocalBackends.toBackendPath(
          yield* backends.get(DesktopBackendManager.BackendInstanceId(backendId)),
          path,
        );
      },
      Effect.provide(context),
    ),
    "localEnvironments.hostEnvironmentId": Effect.fn(
      "desktop.host.localEnvironments.hostEnvironmentId",
    )(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      // A background service sharing this app's DevBench home records its environment id there.
      const contents = yield* fileSystem
        .readFileString(environment.path.join(environment.stateDir, "environment-id"))
        .pipe(Effect.orElseSucceed(() => ""));
      return contents.trim() || null;
    }, Effect.provide(context)),

    "exposure.getState": () => exposure.getState,
    "exposure.setMode": (params) =>
      decode(DesktopServerExposureModeSchema)(params).pipe(
        Effect.flatMap((mode) => exposure.setMode(mode)),
        Effect.flatMap(restartServerIfNeeded),
      ),
    "exposure.setTailscaleServeEnabled": (params) =>
      decode(TailscaleServeInput)(params).pipe(
        Effect.flatMap((input) => exposure.setTailscaleServeEnabled(input)),
        Effect.flatMap(restartServerIfNeeded),
      ),
    "exposure.getAdvertisedEndpoints": () => exposure.getAdvertisedEndpoints,

    "localEnvironment.setEnabled": Effect.fn("desktop.host.localEnvironment.setEnabled")(function* (
      params: unknown,
    ) {
      const enabled = yield* decode(Schema.Boolean)(params);
      const change = yield* appSettings.setLocalEnvironmentEnabled(enabled);
      if (change.changed) yield* shell.call("relaunch");
    }),

    "providerAuth.receive": Effect.fn("desktop.host.providerAuth.receive")(function* (
      params: unknown,
    ) {
      const authorizationUrl = yield* decode(ProviderAuthRequest)(params);
      const callbackUrl = yield* Effect.tryPromise({
        try: (signal) =>
          receiveCodexAuthCallback(
            authorizationUrl,
            (url) =>
              runPromise(
                shell.call("openExternal", { url }).pipe(
                  Effect.map((opened) => opened === true),
                  Effect.orElseSucceed(() => false),
                ),
              ),
            undefined,
            signal,
          ),
        catch: () =>
          new CodexAuthCallbackError({
            detail:
              "Could not receive ChatGPT sign-in on this computer. Try again or paste the redirect URL.",
          }),
      });
      yield* shell.call("revealWindow").pipe(Effect.ignore);
      return callbackUrl;
    }),
    "providerAuth.cancel": (params) =>
      decode(ProviderAuthRequest)(params).pipe(
        Effect.flatMap((authorizationUrl) =>
          Effect.try({
            try: () => cancelCodexAuthCallback(authorizationUrl),
            catch: () => new CodexAuthCallbackError({ detail: "Invalid ChatGPT sign-in request." }),
          }),
        ),
      ),

    "cliCommand.getState": () => cliCommand.state,
    "cliCommand.install": () => cliCommand.install,
    "cliCommand.uninstall": () => cliCommand.uninstall,
    "cliCommand.addToPath": () => cliCommand.addToPath,

    "editors.probeRemote": Effect.fn("desktop.host.editors.probeRemote")(function* () {
      const env = yield* HostProcess.Environment;
      const resolved = yield* Effect.forEach(
        REMOTE_CAPABLE_EDITOR_IDS,
        (editorId) => {
          const editor = EDITORS.find((candidate) => candidate.id === editorId);
          return editor
            ? resolveEditorCommand(editor, env).pipe(Effect.map(Option.isSome))
            : Effect.succeed(false);
        },
        { concurrency: 8 },
      );
      return REMOTE_CAPABLE_EDITOR_IDS.filter((_, index) => resolved[index]);
    }, Effect.provide(context)),
  };

  return methods;
});

const messageOf = (cause: Cause.Cause<unknown>): string => {
  if (Cause.hasInterruptsOnly(cause)) return "The request was cancelled.";
  const error = Cause.squash(cause);
  return error instanceof Error ? error.message : String(error);
};

/**
 * Serves one shell over stdin and stdout until the shell closes stdin. `makeLayer` builds the
 * desktop services on top of the shell connection, which they need for prompts and links.
 */
export const runDesktopHost = Effect.fn("desktop.host.run")(function* <E, R>(
  makeLayer: (
    shell: Layer.Layer<DesktopShell>,
  ) => Layer.Layer<Exclude<DesktopHostServices, DesktopShell>, E, R>,
) {
  const stdio = yield* Stdio.Stdio;
  const outgoing = yield* Queue.unbounded<string>();
  yield* Stream.fromQueue(outgoing).pipe(
    Stream.run(stdio.stdout()),
    Effect.ignoreCause,
    Effect.forkScoped,
  );
  const send = (message: HostOutboundMessage) => {
    Queue.offerUnsafe(outgoing, encodeOutbound(message));
  };

  let nextCallId = 1;
  const pendingCalls = new Map<
    number,
    {
      readonly method: ShellMethod;
      readonly answer: Deferred.Deferred<unknown, DesktopShellCallError>;
    }
  >();
  const call = Effect.fn("desktop.host.callShell")(function* (
    method: ShellMethod,
    params?: unknown,
  ) {
    const id = nextCallId++;
    const answer = yield* Deferred.make<unknown, DesktopShellCallError>();
    pendingCalls.set(id, { method, answer });
    send({ type: "request", id, method, ...(params === undefined ? {} : { params }) });
    return yield* Deferred.await(answer).pipe(
      Effect.ensuring(Effect.sync(() => pendingCalls.delete(id))),
    );
  });
  const shell = DesktopShell.of({
    call,
    emit: Effect.fn("desktop.host.emit")((event: string, payload: unknown) =>
      Effect.sync(() => send({ type: "event", event, payload })),
    ),
  });

  const shellLayer = Layer.succeed(DesktopShell, shell);
  const services = yield* Layer.build(Layer.merge(makeLayer(shellLayer), shellLayer));
  const methods = yield* makeHostMethods.pipe(Effect.provide(services));

  const answer = (id: number, method: string, params: unknown) =>
    Effect.suspend(() => {
      const handler = Object.hasOwn(methods, method) ? methods[method] : undefined;
      return handler === undefined
        ? Effect.fail(new DesktopHostRequestError({ message: `Unknown method ${method}.` }))
        : handler(params);
    }).pipe(
      Effect.exit,
      Effect.flatMap((exit) =>
        Effect.gen(function* () {
          if (Exit.isSuccess(exit)) {
            send({ type: "response", id, result: exit.value ?? null });
            return;
          }
          // Requests can carry passwords and tokens; only the method is logged.
          yield* Effect.logWarning("desktop host request failed", { method });
          send({ type: "response", id, error: { message: messageOf(exit.cause) } });
        }),
      ),
      Effect.forkScoped,
    );

  yield* stdio.stdin.pipe(
    Stream.decodeText(),
    Stream.splitLines,
    Stream.runForEach((line) =>
      Option.match(parseInboundLine(line), {
        onNone: () => Effect.logWarning("desktop host ignored a malformed message"),
        onSome: (message) => {
          if (message.type === "request") {
            return answer(message.id, message.method, message.params);
          }
          return Effect.suspend(() => {
            const pending = pendingCalls.get(message.id);
            if (pending === undefined) return Effect.void;
            return message.error === undefined
              ? Deferred.succeed(pending.answer, message.result)
              : Deferred.fail(
                  pending.answer,
                  new DesktopShellCallError({
                    method: pending.method,
                    message: message.error.message,
                  }),
                );
          });
        },
      }),
    ),
    Effect.ignoreCause,
  );
});
