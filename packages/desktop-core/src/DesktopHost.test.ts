import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, describe, it } from "@effect/vitest";
import type * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Sink from "effect/Sink";
import * as Stdio from "effect/Stdio";
import * as Stream from "effect/Stream";
import * as HttpClient from "effect/http/HttpClient";

import * as DesktopAppSettings from "./DesktopAppSettings.ts";
import * as DesktopBackendManager from "./DesktopBackendManager.ts";
import * as DesktopBackendRegistry from "./DesktopBackendRegistry.ts";
import * as DesktopCliCommand from "./DesktopCliCommand.ts";
import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import * as DesktopHost from "./DesktopHost.ts";
import * as DesktopServerExposure from "./DesktopServerExposure.ts";
import * as DesktopSshEnvironment from "./DesktopSshEnvironment.ts";
import * as DesktopSshPasswordPrompts from "./DesktopSshPasswordPrompts.ts";
import * as DesktopWslBackend from "./DesktopWslBackend.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";
import * as DesktopWslLaunch from "./DesktopWslLaunch.ts";

interface Outbound {
  readonly type: string;
  readonly id?: number;
  readonly method?: string;
  readonly result?: unknown;
  readonly error?: { readonly message: string };
  readonly event?: string;
  readonly payload?: unknown;
}

const readyWsl: DesktopBackendManager.DesktopBackendInstance = {
  id: DesktopBackendManager.BackendInstanceId("wsl:Ubuntu"),
  label: Effect.succeed("WSL (Ubuntu)"),
  start: Effect.void,
  stop: () => Effect.void,
  currentConfig: Effect.succeedSome({
    executablePath: "wsl.exe",
    args: [],
    entryPath: "wsl-runtime.tar.gz",
    cwd: "/",
    env: {},
    extendEnv: false,
    bootstrap: {
      mode: "desktop",
      noBrowser: true,
      port: 3774,
      host: "172.27.0.2",
      desktopBootstrapToken: "launch-token",
      desktopBootstrapSecret: "secret",
      tailscaleServeEnabled: false,
      tailscaleServePort: 443,
    },
    bootstrapDelivery: "stdin",
    httpBaseUrl: new URL("http://172.27.0.2:3774"),
    captureOutput: true,
    preflightFailure: Option.none(),
    runningDistro: "Ubuntu",
  }),
  snapshot: Effect.succeed({
    desiredRunning: true,
    ready: true,
    activePid: Option.some(42),
    restartAttempt: 0,
    restartScheduled: false,
  }),
  waitForReady: () => Effect.succeed(true),
};

const services = (wsl: {
  readonly reconciles: Ref.Ref<number>;
  readonly changes?: Stream.Stream<void>;
}) =>
  Layer.mergeAll(
    DesktopWslEnvironment.layerTest({ isAvailable: true, distros: [] }),
    Layer.mock(DesktopServerExposure.DesktopServerExposure, {}),
    Layer.mock(DesktopSshEnvironment.DesktopSshEnvironment, {}),
    Layer.mock(DesktopSshPasswordPrompts.DesktopSshPasswordPrompts, {}),
    Layer.mock(DesktopCliCommand.DesktopCliCommand, {}),
    // Only the host's own files would need it; none are read here.
    Layer.succeed(
      DesktopEnvironment.DesktopEnvironment,
      {} as DesktopEnvironment.DesktopEnvironment["Service"],
    ),
    Layer.succeed(DesktopWslBackend.DesktopWslBackend, {
      reconcile: Ref.update(wsl.reconciles, (count) => count + 1),
      lastPreflightError: Effect.succeedNone,
      changes: wsl.changes ?? Stream.empty,
    }),
    Layer.mock(DesktopBackendRegistry.DesktopBackendRegistry, {
      list: Effect.succeed([readyWsl]),
    }),
    Layer.succeed(DesktopWslLaunch.DesktopWslLaunch, {
      resolve: () => Effect.die("no launch in this test"),
      currentBootstrapToken: Effect.succeed("current-token"),
    }),
  ).pipe(Layer.provideMerge(DesktopAppSettings.layerTest()));

/** A shell on the other end of the host's stdin and stdout. */
const connect = Effect.fn("connect")(function* (
  wsl: { readonly changes?: Stream.Stream<void> } = {},
) {
  const stdin = yield* Queue.unbounded<Uint8Array, Cause.Done>();
  const stdout = yield* Queue.unbounded<Outbound>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let buffered = "";
  const stdio = Stdio.layerTest({
    stdin: Stream.fromQueue(stdin),
    stdout: () =>
      Sink.forEach((chunk: string | Uint8Array) =>
        Effect.sync(() => {
          buffered += typeof chunk === "string" ? chunk : decoder.decode(chunk);
          const lines = buffered.split("\n");
          buffered = lines.pop() ?? "";
          for (const line of lines) Queue.offerUnsafe(stdout, JSON.parse(line) as Outbound);
        }),
      ),
  });
  const reconciles = yield* Ref.make(0);
  yield* DesktopHost.runDesktopHost(() => services({ reconciles, ...wsl })).pipe(
    // The stdio layer comes last, so it stands in for the process's own.
    Effect.provide(
      Layer.mergeAll(
        NodeServices.layer,
        Layer.succeed(
          HttpClient.HttpClient,
          HttpClient.make(() => Effect.die("no network in this test")),
        ),
        stdio,
      ),
    ),
    Effect.forkScoped,
  );
  return {
    send: (message: unknown) => Queue.offer(stdin, encoder.encode(`${JSON.stringify(message)}\n`)),
    next: Queue.take(stdout),
    reconciles: Ref.get(reconciles),
  };
});

describe("DesktopHost", () => {
  it.effect("answers a method it does not have with an error", () =>
    Effect.gen(function* () {
      const shell = yield* connect();
      yield* shell.send({ type: "request", id: 7, method: "constructor" });
      const response = yield* shell.next;
      assert.equal(response.id, 7);
      assert.equal(response.error?.message, "Unknown method constructor.");
    }).pipe(Effect.scoped),
  );

  it.effect("rejects malformed parameters before they reach a service", () =>
    Effect.gen(function* () {
      const shell = yield* connect();
      yield* shell.send({ type: "request", id: 1, method: "wsl.setOnly", params: "yes" });
      const response = yield* shell.next;
      assert.equal(response.error?.message, "Invalid request.");
    }).pipe(Effect.scoped),
  );

  it.effect("turns the WSL backend on and starts it", () =>
    Effect.gen(function* () {
      const shell = yield* connect();
      yield* shell.send({ type: "request", id: 1, method: "wsl.setBackendEnabled", params: true });
      const response = yield* shell.next;
      assert.equal(response.id, 1);
      assert.isUndefined(response.error);
      assert.include(response.result as object, { enabled: true });
      assert.equal(yield* shell.reconciles, 1);
    }).pipe(Effect.scoped),
  );

  it.effect("keeps the primary on Windows when asked for WSL only", () =>
    Effect.gen(function* () {
      const shell = yield* connect();
      yield* shell.send({ type: "request", id: 1, method: "wsl.setOnly", params: true });
      const response = yield* shell.next;
      assert.include(response.error?.message ?? "", "Turn off WSL only");
      assert.equal(yield* shell.reconciles, 0);
    }).pipe(Effect.scoped),
  );

  it.effect("tells the shell the local environments when the WSL backend changes", () =>
    Effect.gen(function* () {
      const shell = yield* connect({ changes: Stream.make(undefined) });
      const event = yield* shell.next;
      assert.equal(event.type, "event");
      assert.equal(event.event, DesktopHost.LOCAL_ENVIRONMENTS_EVENT);
      assert.deepEqual(event.payload, [
        {
          id: "wsl:Ubuntu",
          label: "WSL (Ubuntu)",
          runningDistro: "Ubuntu",
          httpBaseUrl: "http://172.27.0.2:3774/",
          wsBaseUrl: "ws://172.27.0.2:3774/",
          bootstrapToken: "current-token",
        },
      ]);
    }).pipe(Effect.scoped),
  );

  it.effect("saves the update track the shell's updater follows", () =>
    Effect.gen(function* () {
      const shell = yield* connect();
      yield* shell.send({
        type: "request",
        id: 1,
        method: "shell.setUpdateChannel",
        params: "nightly",
      });
      assert.deepEqual(yield* shell.next, { type: "response", id: 1, result: null });
      yield* shell.send({
        type: "request",
        id: 2,
        method: "shell.setUpdateChannel",
        params: "beta",
      });
      assert.equal((yield* shell.next).error?.message, "Invalid request.");
    }).pipe(Effect.scoped),
  );

  it.effect("asks the shell to relaunch once the local environment is turned off", () =>
    Effect.gen(function* () {
      const shell = yield* connect();
      yield* shell.send({
        type: "request",
        id: 3,
        method: "localEnvironment.setEnabled",
        params: false,
      });
      const relaunch = yield* shell.next;
      assert.equal(relaunch.type, "request");
      assert.equal(relaunch.method, "relaunch");
      yield* shell.send({ type: "response", id: relaunch.id, result: null });
      const response = yield* shell.next;
      assert.deepEqual(response, { type: "response", id: 3, result: null });
    }).pipe(Effect.scoped),
  );
});
