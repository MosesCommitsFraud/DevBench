import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, describe, it } from "@effect/vitest";
import type * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Sink from "effect/Sink";
import * as Stdio from "effect/Stdio";
import * as Stream from "effect/Stream";
import * as HttpClient from "effect/http/HttpClient";

import * as DesktopAppSettings from "./DesktopAppSettings.ts";
import * as DesktopCliCommand from "./DesktopCliCommand.ts";
import * as DesktopHost from "./DesktopHost.ts";
import * as DesktopServerExposure from "./DesktopServerExposure.ts";
import * as DesktopSshEnvironment from "./DesktopSshEnvironment.ts";
import * as DesktopSshPasswordPrompts from "./DesktopSshPasswordPrompts.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";

interface Outbound {
  readonly type: string;
  readonly id?: number;
  readonly method?: string;
  readonly result?: unknown;
  readonly error?: { readonly message: string };
}

const services = () =>
  Layer.mergeAll(
    DesktopAppSettings.layerTest(),
    DesktopWslEnvironment.layerTest({ isAvailable: true, distros: [] }),
    Layer.mock(DesktopServerExposure.DesktopServerExposure, {}),
    Layer.mock(DesktopSshEnvironment.DesktopSshEnvironment, {}),
    Layer.mock(DesktopSshPasswordPrompts.DesktopSshPasswordPrompts, {}),
    Layer.mock(DesktopCliCommand.DesktopCliCommand, {}),
  );

/** A shell on the other end of the host's stdin and stdout. */
const connect = Effect.gen(function* () {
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
  yield* DesktopHost.runDesktopHost(() => services()).pipe(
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
  };
});

describe("DesktopHost", () => {
  it.effect("answers a method it does not have with an error", () =>
    Effect.gen(function* () {
      const shell = yield* connect;
      yield* shell.send({ type: "request", id: 7, method: "constructor" });
      const response = yield* shell.next;
      assert.equal(response.id, 7);
      assert.equal(response.error?.message, "Unknown method constructor.");
    }).pipe(Effect.scoped),
  );

  it.effect("rejects malformed parameters before they reach a service", () =>
    Effect.gen(function* () {
      const shell = yield* connect;
      yield* shell.send({ type: "request", id: 1, method: "wsl.setOnly", params: "yes" });
      const response = yield* shell.next;
      assert.equal(response.error?.message, "Invalid request.");
    }).pipe(Effect.scoped),
  );

  it.effect("says it does not run a WSL backend instead of turning one on", () =>
    Effect.gen(function* () {
      const shell = yield* connect;
      yield* shell.send({ type: "request", id: 1, method: "wsl.setBackendEnabled", params: true });
      const response = yield* shell.next;
      assert.equal(response.error?.message, "This desktop app does not run a WSL backend yet.");
    }).pipe(Effect.scoped),
  );

  it.effect("asks the shell to relaunch once the local environment is turned off", () =>
    Effect.gen(function* () {
      const shell = yield* connect;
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
