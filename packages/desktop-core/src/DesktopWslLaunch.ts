// @effect-diagnostics nodeBuiltinImport:off -- The distro's address is compared with this machine's interfaces.
import * as NodeOS from "node:os";

import { currentDesktopBootstrapToken } from "@devbench/shared/desktopBootstrapToken";
import {
  DESKTOP_READINESS_CHALLENGE_PARAM,
  DESKTOP_READINESS_PROOF_PATH,
  isValidDesktopReadinessProof,
} from "@devbench/shared/desktopReadinessProof";
import * as HostProcess from "@devbench/shared/HostProcess";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Mac from "effect/crypto/Mac";
import * as Effect from "effect/Effect";
import * as Hex from "effect/encoding/Hex";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PlatformError from "effect/PlatformError";
import * as SynchronizedRef from "effect/SynchronizedRef";

import type * as DesktopBackendManager from "./DesktopBackendManager.ts";
import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";
import * as DesktopWslServerTree from "./DesktopWslServerTree.ts";

/** Starts the WSL backend a shell runs next to its own: how to launch it, on which port and distro. */
export class DesktopWslLaunch extends Context.Service<
  DesktopWslLaunch,
  {
    readonly resolve: (input: {
      readonly port: number;
      readonly distro: string | null;
      /** All interfaces, for a WSL primary that offers network access. */
      readonly listenWide?: boolean;
    }) => Effect.Effect<
      DesktopBackendManager.DesktopBackendStartConfig,
      PlatformError.PlatformError
    >;
    /** The token a page exchanges for a session with the backends this launch starts. */
    readonly currentBootstrapToken: Effect.Effect<string>;
  }
>()("@devbench/desktop-core/DesktopWslLaunch") {}

const DESKTOP_BACKEND_ENV_NAMES = [
  "DEVBENCH_PORT",
  "DEVBENCH_MODE",
  "DEVBENCH_NO_BROWSER",
  "DEVBENCH_HOST",
  "DEVBENCH_DESKTOP_WS_URL",
  "DEVBENCH_DESKTOP_LAN_HOST",
  "DEVBENCH_DESKTOP_HTTPS_ENDPOINTS",
  "DEVBENCH_TAILSCALE_SERVE",
  "DEVBENCH_TAILSCALE_SERVE_PORT",
] as const;

// Windows forwards these variables into WSL only through WSLENV.
const WSL_FORWARDED_ENV_NAMES = [
  "OPENAI_API_KEY",
  "ANTHROPIC_API_KEY",
  "DO_NOT_TRACK",
  "DEVBENCH_FEATURE_FLAGS",
] as const;

const WSL_SERVER_SYSTEM_PATH = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/** The packaged Linux CLI runtime a shell installs into the distro, next to its SHA-256. */
export const WSL_RUNTIME_ARCHIVE_NAME = "wsl-runtime.tar.gz";
export const WSL_RUNTIME_ARCHIVE_HASH_NAME = `${WSL_RUNTIME_ARCHIVE_NAME}.sha256`;
const SHA256_HEX_PATTERN = /^[0-9a-f]{64}$/i;
const WSL_TRANSIENT_PREFLIGHT_RETRY_LIMIT = 12;

const nodeBinDirOf = (nodePath: string): string => {
  const lastSlash = nodePath.lastIndexOf("/");
  return lastSlash > 0 ? nodePath.slice(0, lastSlash) : "/usr/bin";
};

/** Unsets variables a parent DevBench process may leak that would override the bootstrap. */
export const backendChildEnvPatch = (): Record<string, string | undefined> =>
  Object.fromEntries(DESKTOP_BACKEND_ENV_NAMES.map((name) => [name, undefined]));

const getWslEnvEntryName = (entry: string): string => {
  const slashIndex = entry.indexOf("/");
  return slashIndex === -1 ? entry : entry.slice(0, slashIndex);
};

const mergeWslEnv = (
  existingWslEnv: string | undefined,
  forwardedEnvNames: ReadonlyArray<string>,
): string | undefined => {
  const existing = existingWslEnv?.trim() ?? "";

  const seenNames = new Set(
    existing
      .split(":")
      .map((entry) => getWslEnvEntryName(entry.trim()))
      .filter((name) => name.length > 0),
  );

  const additions = forwardedEnvNames.filter((name) => !seenNames.has(name));

  // Preserve empty segments and duplicates in the user's WSLENV; only append required variables.
  const parts = [existing, ...additions].filter((part) => part.length > 0);
  return parts.length > 0 ? parts.join(":") : undefined;
};

export interface SharedBootstrapInput {
  readonly bootstrapToken: string;
  readonly bootstrapSecret: string;
  readonly hostScope: string;
}

// Matches the server's DESKTOP_HOST_SCOPE_ENV.
export const DESKTOP_HOST_SCOPE_ENV = "DEVBENCH_DESKTOP_HOST_SCOPE";
const HOST_SCOPE_FILE_NAME = "desktop-host-scope";
const HOST_SCOPE_PATTERN = /^[0-9a-f]{32}$/;

/**
 * Not a credential: it only tells this install's Windows and WSL servers that
 * they run on one machine, so usage both read from one Windows directory counts
 * once. Persisted so summaries from earlier launches still match.
 */
export const readOrCreateHostScope = Effect.gen(function* () {
  const fileSystem = yield* FileSystem.FileSystem;
  const environment = yield* DesktopEnvironment.DesktopEnvironment;
  const random = yield* SecureRandom.SecureRandom;
  const scopePath = environment.path.join(environment.stateDir, HOST_SCOPE_FILE_NAME);
  const existing = (yield* fileSystem
    .readFileString(scopePath)
    .pipe(Effect.orElseSucceed(() => ""))).trim();
  if (HOST_SCOPE_PATTERN.test(existing)) return existing;
  const scope = Hex.encode(yield* random.randomBytes(16).pipe(Effect.orDie));
  yield* fileSystem.makeDirectory(environment.stateDir, { recursive: true }).pipe(
    Effect.andThen(fileSystem.writeFileString(scopePath, scope)),
    Effect.catch((cause) =>
      Effect.logWarning("Could not persist the desktop host scope.", { cause }),
    ),
  );
  return scope;
});

type WslPreflightRuntime =
  | {
      readonly kind: "executable";
      readonly entryPath: string;
    }
  | {
      readonly kind: "node-script";
      // Launch the exact Node path probed with node-pty, even if later PATH lookup would resolve another version.
      readonly nodePath: string;
      readonly linuxEntryPath: string;
    };

interface WslPreflightSuccess {
  readonly _tag: "Ready";
  readonly runningDistro: string;
  readonly windowsEntryPath: string;
  readonly runtime: WslPreflightRuntime;
  readonly resolvedPath: string;
  readonly devbenchHome: string | null;
  readonly runtimeId?: string;
}

interface WslPreflightFailure {
  readonly _tag: "Failed";
  readonly reason: string;
  readonly fatal: boolean;
  readonly retryLimit?: number;
}

const parseWslRuntimeArchiveHash = (value: string): string | null => {
  const trimmed = value.trim();
  return SHA256_HEX_PATTERN.test(trimmed) ? trimmed.toLowerCase() : null;
};

type FailedNodePtyResult = Extract<
  DesktopWslEnvironment.EnsureWslNodePtyResult,
  { readonly ok: false }
>;

const runWslPreflight = Effect.fn("desktop.wslLaunch.preflight")(function* (input: {
  readonly distro: string | null;
  readonly runtimeArchive: DesktopWslEnvironment.WslRuntimeArchive | null;
  readonly allowBuild: boolean;
  readonly nodeEngineRange: string;
  readonly devbenchHome: string | null;
}): Effect.fn.Return<
  WslPreflightSuccess | WslPreflightFailure,
  never,
  | DesktopEnvironment.DesktopEnvironment
  | DesktopWslEnvironment.DesktopWslEnvironment
  | DesktopWslServerTree.DesktopWslServerTree
  | FileSystem.FileSystem
> {
  const environment = yield* DesktopEnvironment.DesktopEnvironment;
  const wslEnv = yield* DesktopWslEnvironment.DesktopWslEnvironment;
  const wslServerTree = yield* DesktopWslServerTree.DesktopWslServerTree;
  const fileSystem = yield* FileSystem.FileSystem;

  const wslAvailable = yield* wslEnv.isAvailable;
  if (!wslAvailable) {
    return {
      _tag: "Failed",
      reason: "WSL is not available on this system",
      fatal: false,
    } as const;
  }

  const distroProbe = yield* wslEnv.probeDistros.pipe(
    Effect.map((distros) => ({ _tag: "Success", distros }) as const),
    Effect.catch((error) => Effect.succeed({ _tag: "Failure", error } as const)),
  );
  if (distroProbe._tag === "Failure") {
    return {
      _tag: "Failed",
      reason: `Unable to list WSL distributions: ${distroProbe.error.message}`,
      fatal: false,
    } as const;
  }

  const installedDistros = distroProbe.distros;
  const runningDistro = input.distro
    ? (installedDistros.find(
        (installed) => installed.name.toLowerCase() === input.distro?.toLowerCase(),
      )?.name ?? null)
    : (installedDistros.find((installed) => installed.isDefault)?.name ?? null);
  if (runningDistro === null) {
    return {
      _tag: "Failed",
      reason: input.distro
        ? `WSL distro is not installed: ${input.distro}`
        : installedDistros.length === 0
          ? "WSL has no installed distributions"
          : "WSL has no default distribution",
      fatal: true,
    } as const;
  }

  const nodePtyOptions = {
    allowBuild: input.allowBuild,
    nodeEngineRange: input.nodeEngineRange,
  };
  const failedNodePty = (result: FailedNodePtyResult) =>
    ({
      _tag: "Failed",
      reason: `WSL node-pty unavailable: ${result.reason}`,
      fatal: result.fatal,
      ...(result.retryLimit === undefined ? {} : { retryLimit: result.retryLimit }),
    }) as const;
  // The shell's override wins over the home the distro's login shell exports.
  const homeOf = (probed: string | null) => input.devbenchHome ?? probed;

  const resolveMountedAppRoot = Effect.gen(function* () {
    const serverTree = yield* wslServerTree.ensure;
    if (!serverTree.ok) {
      return { ok: false, reason: serverTree.reason, fatal: serverTree.fatal } as const;
    }
    const windowsEntryPath = environment.path.join(serverTree.root, "apps/server/dist/bin.mjs");
    const entryExists = yield* fileSystem
      .exists(windowsEntryPath)
      .pipe(Effect.orElseSucceed(() => false));
    if (!entryExists) {
      return {
        ok: false,
        reason: `missing server entry at ${windowsEntryPath}`,
        fatal: true,
      } as const;
    }
    const mountedAppRoot = yield* wslEnv.windowsToWslPath(runningDistro, serverTree.root);
    return Option.isNone(mountedAppRoot)
      ? ({
          ok: false,
          reason: `wslpath conversion failed for ${serverTree.root}`,
          fatal: false,
        } as const)
      : ({ ok: true, windowsEntryPath, linuxAppRoot: mountedAppRoot.value } as const);
  });

  let stagedFailure: { readonly reason: string } | undefined;
  const failedStaged = (failure: { readonly reason: string }) =>
    ({
      _tag: "Failed",
      reason: `WSL runtime unavailable: ${failure.reason}`,
      fatal: true,
    }) as const;

  if (input.runtimeArchive !== null) {
    // Staged runtimes bundle Node and node-pty; provider PATH discovery must not require them.
    // Probe first: the runtime cache lives under the login shell's DEVBENCH_HOME.
    const stagedProbe = yield* wslEnv.probeRuntime(runningDistro);
    if (stagedProbe.ok) {
      const devbenchHome = homeOf(stagedProbe.devbenchHome);
      const runtime = yield* wslEnv.prepareRuntime(
        runningDistro,
        input.runtimeArchive,
        devbenchHome,
      );
      if (runtime.ok) {
        yield* wslServerTree.cleanupLegacy;
        return {
          _tag: "Ready",
          runningDistro,
          windowsEntryPath: input.runtimeArchive.windowsPath,
          runtime: { kind: "executable", entryPath: `${runtime.linuxAppRoot}/devbench` },
          resolvedPath: stagedProbe.resolvedPath,
          devbenchHome,
          runtimeId: input.runtimeArchive.runtimeId,
        } as const;
      }
      stagedFailure = { reason: runtime.reason };
      yield* Effect.logWarning(
        "Could not stage the WSL runtime; launching from the mounted server tree instead.",
        { reason: runtime.reason },
      );
    } else {
      yield* Effect.logWarning(
        "The staged WSL runtime probe failed; retrying from the mounted server tree.",
        { reason: stagedProbe.reason },
      );
      stagedFailure = { reason: stagedProbe.reason };
    }
  }

  const mounted = yield* resolveMountedAppRoot;
  if (!mounted.ok) {
    return stagedFailure && mounted.fatal
      ? failedStaged(stagedFailure)
      : ({ _tag: "Failed", reason: mounted.reason, fatal: mounted.fatal } as const);
  }

  const nodePtyResult = yield* wslEnv.ensureNodePty(
    runningDistro,
    mounted.linuxAppRoot,
    nodePtyOptions,
  );
  if (!nodePtyResult.ok) {
    // Only substitute a staged failure for a fatal mounted failure; transient /mnt failures must remain retryable.
    return stagedFailure && nodePtyResult.fatal
      ? failedStaged(stagedFailure)
      : failedNodePty(nodePtyResult);
  }

  return {
    _tag: "Ready",
    runningDistro,
    windowsEntryPath: mounted.windowsEntryPath,
    runtime: {
      kind: "node-script",
      nodePath: nodePtyResult.nodePath,
      linuxEntryPath: `${mounted.linuxAppRoot}/apps/server/dist/bin.mjs`,
    },
    resolvedPath: nodePtyResult.resolvedPath,
    devbenchHome: homeOf(nodePtyResult.devbenchHome),
  } as const;
});

// In WSL2 mirrored mode, eth0 matches a host IP; use loopback for the renderer.
const isLocalHostIpv4 = (ip: string): boolean => {
  const interfaces = NodeOS.networkInterfaces();
  for (const list of Object.values(interfaces)) {
    if (!list) continue;
    for (const entry of list) {
      const family = String(entry.family);
      if ((family === "IPv4" || family === "4") && entry.address === ip) return true;
    }
  }
  return false;
};

export interface LaunchReadiness {
  readonly secret: string;
  readonly probe: Effect.Effect<DesktopBackendManager.BackendReadinessProbe>;
}

/** A secret per launch: only the backend started with it can pass that launch's probe. */
export const makeLaunchReadiness = Effect.gen(function* () {
  const random = yield* SecureRandom.SecureRandom;
  const mac = yield* Mac.Mac;
  const secret = Hex.encode(yield* random.randomBytes(32));
  const probe = Effect.gen(function* () {
    const challenge = Hex.encode(yield* random.randomBytes(16).pipe(Effect.orDie));
    return {
      path: `${DESKTOP_READINESS_PROOF_PATH}?${DESKTOP_READINESS_CHALLENGE_PARAM}=${challenge}`,
      accept: (body: string) =>
        isValidDesktopReadinessProof(secret, challenge, body).pipe(
          Effect.provideService(Mac.Mac, mac),
        ),
    };
  });
  return { secret, probe } satisfies LaunchReadiness;
});

/** Where the Linux runtime archive is, if this shell ships one; its hash sits next to it. */
export const readRuntimeArchive = Effect.fn("desktop.wslLaunch.readRuntimeArchive")(function* (
  archivePath: string,
) {
  const fileSystem = yield* FileSystem.FileSystem;
  const hashPath = `${archivePath}.sha256`;
  const hasArchive = yield* fileSystem.exists(archivePath).pipe(Effect.orElseSucceed(() => false));
  if (!hasArchive) return null;
  const archiveHash = yield* fileSystem.readFileString(hashPath).pipe(
    Effect.map(parseWslRuntimeArchiveHash),
    Effect.orElseSucceed(() => null),
  );
  if (archiveHash === null) {
    yield* Effect.logWarning(
      "Ignoring the WSL runtime archive because its SHA-256 identity is missing or invalid; launching from the mounted server tree instead.",
      { hashPath },
    );
    return null;
  }
  return {
    windowsPath: archivePath,
    runtimeId: `sha256-${archiveHash}`,
    sha256: archiveHash,
  } satisfies DesktopWslEnvironment.WslRuntimeArchive;
});

export interface ResolveWslStartConfigInput extends SharedBootstrapInput {
  readonly port: number;
  readonly distro: string | null;
  readonly readiness: LaunchReadiness;
  /** The packaged Linux runtime, or null to run the mounted server tree with the distro's Node. */
  readonly runtimeArchivePath: string | null;
  readonly nodeEngineRange: string;
  /** Lets the distro build node-pty for the mounted tree (development). */
  readonly allowBuild: boolean;
  /** Overrides the DEVBENCH_HOME the distro's login shell exports. */
  readonly devbenchHome?: string | null;
  /** All interfaces, for a WSL primary that offers network access. */
  readonly listenWide?: boolean;
}

export const resolveWslStartConfig = Effect.fn("desktop.wslLaunch.resolveStartConfig")(function* (
  input: ResolveWslStartConfigInput,
): Effect.fn.Return<
  DesktopBackendManager.DesktopBackendStartConfig,
  never,
  | DesktopEnvironment.DesktopEnvironment
  | DesktopWslEnvironment.DesktopWslEnvironment
  | DesktopWslServerTree.DesktopWslServerTree
  | FileSystem.FileSystem
> {
  const environment = yield* DesktopEnvironment.DesktopEnvironment;
  const wslEnvironment = yield* DesktopWslEnvironment.DesktopWslEnvironment;
  const env = yield* HostProcess.Environment;

  const runtimeArchive =
    input.runtimeArchivePath === null ? null : yield* readRuntimeArchive(input.runtimeArchivePath);

  const preflight = yield* runWslPreflight({
    distro: input.distro,
    runtimeArchive,
    allowBuild: input.allowBuild,
    nodeEngineRange: input.nodeEngineRange,
    devbenchHome: input.devbenchHome ?? null,
  });

  // Pin the preflight distro so a default change cannot race backend startup.
  const runningDistro = preflight._tag === "Ready" ? preflight.runningDistro : null;
  const distroForConfig = runningDistro ?? input.distro;

  const distroIp = yield* wslEnvironment.getDistroIp(distroForConfig);
  const usesSharedNetworkStack = Option.match(distroIp, {
    onNone: () => false,
    onSome: (ip) => isLocalHostIpv4(ip),
  });
  // wslhost loopback forwarding is unreliable on some Windows hosts, so a NAT distro is reached
  // at its own address, which only this machine can route to. Mirrored networking shares the
  // host's interfaces, where anything but loopback would reach the network.
  const rendererHost = usesSharedNetworkStack
    ? "127.0.0.1"
    : Option.getOrElse(distroIp, () => "127.0.0.1");
  const bindHost = input.listenWide === true ? "0.0.0.0" : rendererHost;
  const httpBaseUrl = new URL(`http://${rendererHost}:${input.port}`);

  const bootstrap = {
    mode: "desktop" as const,
    noBrowser: true,
    port: input.port,
    // Omit devbenchHome to keep the Linux backend from sharing the primary's Windows SQLite file.
    host: bindHost,
    desktopBootstrapToken: input.bootstrapToken,
    desktopBootstrapSecret: input.bootstrapSecret,
    desktopReadinessSecret: input.readiness.secret,
    // PortSchema rejects 0 even when Tailscale Serve is disabled.
    tailscaleServeEnabled: false,
    tailscaleServePort: 443,
  };

  const distroArgs = distroForConfig ? ["-d", distroForConfig] : [];
  const forwardedEnv: Record<string, string> = { [DESKTOP_HOST_SCOPE_ENV]: input.hostScope };
  const forwardedEnvNames: string[] = [DESKTOP_HOST_SCOPE_ENV];
  for (const name of WSL_FORWARDED_ENV_NAMES) {
    const value = env[name];
    if (value !== undefined && value.length > 0) {
      forwardedEnv[name] = value;
      forwardedEnvNames.push(name);
    }
  }

  const parentEnvWithoutDevBenchHome: Record<string, string | undefined> = {};
  for (const [key, value] of Object.entries(env)) {
    if (key === "DEVBENCH_HOME") continue;
    parentEnvWithoutDevBenchHome[key] = value;
  }
  const wslEnv = mergeWslEnv(parentEnvWithoutDevBenchHome.WSLENV, forwardedEnvNames);

  const baseConfig = {
    executablePath: "wsl.exe",
    entryPath:
      preflight._tag === "Ready" ? preflight.windowsEntryPath : environment.backendEntryPath,
    cwd: environment.backendCwd,
    env: {
      ...parentEnvWithoutDevBenchHome,
      ...backendChildEnvPatch(),
      ...forwardedEnv,
      ...(wslEnv !== undefined ? { WSLENV: wslEnv } : {}),
    },
    // env already excludes DEVBENCH_HOME; merging the host env would restore it.
    extendEnv: false,
    bootstrap,
    bootstrapDelivery: "stdin" as const,
    httpBaseUrl,
    // wsl.exe carries no control channel, so the backend proves over HTTP that it is this launch.
    readinessProbe: input.readiness.probe,
    captureOutput: true,
    ...(runningDistro !== null ? { runningDistro } : {}),
  };

  // Explicit --dev-url keeps WSL state in dev/ rather than userdata/.
  const devUrlArgs = Option.match(environment.devServerUrl, {
    onNone: () => [] as ReadonlyArray<string>,
    onSome: (url) => ["--dev-url", url.href],
  });

  if (preflight._tag === "Failed") {
    const retryLimit =
      preflight.retryLimit ?? (preflight.fatal ? undefined : WSL_TRANSIENT_PREFLIGHT_RETRY_LIMIT);
    return {
      ...baseConfig,
      args: [...distroArgs, "--", "node", "--version"],
      preflightFailure: Option.some({
        reason: preflight.reason,
        fatal: preflight.fatal,
        ...(retryLimit === undefined ? {} : { retryLimit }),
      }),
    } satisfies DesktopBackendManager.DesktopBackendStartConfig;
  }

  // wsl.exe --exec omits the login-shell PATH needed to find provider CLIs and npm.
  const runtime = preflight.runtime;
  const launchPath =
    runtime.kind === "executable"
      ? `${WSL_SERVER_SYSTEM_PATH}:${preflight.resolvedPath}`
      : `${nodeBinDirOf(runtime.nodePath)}:${WSL_SERVER_SYSTEM_PATH}:${preflight.resolvedPath}`;
  const command =
    runtime.kind === "executable"
      ? [runtime.entryPath]
      : [runtime.nodePath, runtime.linuxEntryPath];

  return {
    ...baseConfig,
    args: [
      ...distroArgs,
      // WSL otherwise inherits the Windows-mounted desktop working directory.
      "--cd",
      "~",
      "--exec",
      "env",
      `PATH=${launchPath}`,
      ...(preflight.devbenchHome === null ? [] : [`DEVBENCH_HOME=${preflight.devbenchHome}`]),
      ...command,
      "--bootstrap-fd",
      "0",
      ...devUrlArgs,
    ],
    preflightFailure: Option.none(),
    ...(preflight.runtimeId === undefined
      ? {}
      : { wslRuntimeId: preflight.runtimeId, wslDevBenchHome: preflight.devbenchHome }),
  } satisfies DesktopBackendManager.DesktopBackendStartConfig;
});

/**
 * The secret behind the tokens a page exchanges for a session with a backend this shell started.
 * One per process: every backend it starts accepts the same rotating token.
 */
export const makeBootstrapSecret = Effect.gen(function* () {
  const random = yield* SecureRandom.SecureRandom;
  const mac = yield* Mac.Mac;
  // Random generation yields; serialize it so concurrent backends cannot capture distinct bootstrap secrets.
  const secretRef = yield* SynchronizedRef.make(Option.none<string>());
  const secret = SynchronizedRef.modifyEffect(secretRef, (current) =>
    Option.match(current, {
      onSome: (secret) => Effect.succeed([secret, current] as const),
      onNone: () =>
        random.randomBytes(32).pipe(
          Effect.map((bytes) => {
            const secret = Hex.encode(bytes);
            return [secret, Option.some(secret)] as const;
          }),
        ),
    }),
  );
  const currentToken = Effect.gen(function* () {
    return yield* currentDesktopBootstrapToken(yield* secret, yield* Clock.currentTimeMillis).pipe(
      Effect.provideService(Mac.Mac, mac),
    );
  });
  return { secret, currentToken };
});

export interface StandaloneOptions {
  readonly runtimeArchivePath: string | null;
  readonly nodeEngineRange: string;
  readonly devbenchHome: string | null;
}

/** For a shell that runs only the WSL backend here; its own primary is started elsewhere. */
export const layerStandalone = (options: StandaloneOptions) =>
  Layer.effect(
    DesktopWslLaunch,
    Effect.gen(function* () {
      const context = yield* Effect.context<
        | DesktopEnvironment.DesktopEnvironment
        | DesktopWslEnvironment.DesktopWslEnvironment
        | DesktopWslServerTree.DesktopWslServerTree
        | FileSystem.FileSystem
        | SecureRandom.SecureRandom
        | Mac.Mac
      >();
      const environment = yield* DesktopEnvironment.DesktopEnvironment;
      const bootstrapSecret = yield* makeBootstrapSecret;
      const hostScope = yield* Effect.cached(readOrCreateHostScope.pipe(Effect.provide(context)));
      return DesktopWslLaunch.of({
        currentBootstrapToken: bootstrapSecret.currentToken,
        resolve: Effect.fnUntraced(function* (input) {
          return yield* resolveWslStartConfig({
            ...input,
            bootstrapSecret: yield* bootstrapSecret.secret,
            bootstrapToken: yield* bootstrapSecret.currentToken,
            hostScope: yield* hostScope,
            readiness: yield* makeLaunchReadiness,
            runtimeArchivePath: options.runtimeArchivePath,
            nodeEngineRange: options.nodeEngineRange,
            allowBuild: !environment.isPackaged,
            devbenchHome: options.devbenchHome,
          });
        }, Effect.provide(context)),
      });
    }),
  );
