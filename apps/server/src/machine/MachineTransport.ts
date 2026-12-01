import { resolveSshCommand } from "@devbench/ssh/command";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { ChildProcess, ChildProcessSpawner } from "effect/process";

import { type SshInvocation, sshFailureLine } from "./machineCommands.ts";
import { type MagicPacketTarget, sendUdpBroadcast } from "./wakeOnLan.ts";

export class MachineTransportError extends Schema.TaggedError<MachineTransportError>()(
  "MachineTransportError",
  {
    operation: Schema.Literals(["ssh", "wake-on-lan"]),
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return this.operation === "ssh"
      ? "Could not start ssh on the machine running DevBench."
      : "Could not send the Wake-on-LAN packet.";
  }
}

export interface SshRunInput {
  readonly invocation: SshInvocation;
  /** One remote command line, run by the remote login shell. */
  readonly command: string;
  readonly stdin?: string;
  readonly timeoutMs: number;
  /** Bytes kept of each of stdout and stderr; the rest is read and dropped. */
  readonly maxOutputBytes: number;
}

export interface SshRunResult {
  /** Null when the run hit `timeoutMs` and was stopped. */
  readonly exitCode: number | null;
  readonly stdout: Uint8Array;
  readonly stderr: string;
  readonly stdoutTruncated: boolean;
  readonly stderrTruncated: boolean;
}

export interface TunnelInput {
  readonly invocation: SshInvocation;
  /** As the machine sees it. */
  readonly host: string;
  readonly port: number;
}

/** Called from the tunnel's own fibers: bytes that arrived, and why it ended (once). */
export interface TunnelHandlers {
  readonly onData: (bytes: Uint8Array) => void;
  readonly onClose: (reason: string) => void;
}

/** A TCP connection the machine opened for DevBench, carried over ssh's stdin and stdout. */
export interface Tunnel {
  readonly write: (bytes: Uint8Array) => void;
  readonly close: () => void;
}

/** The ways DevBench reaches a machine: ssh, a port through it, and a UDP broadcast while it sleeps. */
export class MachineTransport extends Context.Service<
  MachineTransport,
  {
    /** `ssh` or `ssh.exe`, for a ProxyCommand that starts ssh again. */
    readonly sshCommand: string;
    readonly ssh: (input: SshRunInput) => Effect.Effect<SshRunResult, MachineTransportError>;
    readonly tunnel: (
      input: TunnelInput,
      handlers: TunnelHandlers,
    ) => Effect.Effect<Tunnel, MachineTransportError>;
    readonly sendWakePacket: (
      target: MagicPacketTarget,
    ) => Effect.Effect<void, MachineTransportError>;
  }
>()("devbench/machine/MachineTransport") {}

class Capped {
  readonly #chunks: Array<Uint8Array> = [];
  #size = 0;
  truncated = false;
  readonly limit: number;
  constructor(limit: number) {
    this.limit = limit;
  }
  push(chunk: Uint8Array) {
    const room = this.limit - this.#size;
    if (room <= 0) {
      if (chunk.length > 0) this.truncated = true;
      return;
    }
    const kept = chunk.length > room ? chunk.subarray(0, room) : chunk;
    if (kept.length < chunk.length) this.truncated = true;
    this.#chunks.push(kept);
    this.#size += kept.length;
  }
  bytes(): Uint8Array {
    const out = new Uint8Array(this.#size);
    let offset = 0;
    for (const chunk of this.#chunks) {
      out.set(chunk, offset);
      offset += chunk.length;
    }
    return out;
  }
}

const make = Effect.gen(function* () {
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
  const sshCommand = yield* resolveSshCommand;

  const ssh = Effect.fn("MachineTransport.ssh")(function* (input: SshRunInput) {
    const stdout = new Capped(input.maxOutputBytes);
    const stderr = new Capped(input.maxOutputBytes);
    const args = [...input.invocation.args, "--", input.invocation.destination, input.command];
    const encoder = new TextEncoder();
    const run = Effect.scoped(
      Effect.gen(function* () {
        const child = yield* spawner.spawn(
          ChildProcess.make(sshCommand, args, {
            extendEnv: true,
            forceKillAfter: "1 second",
            stdin: {
              stream:
                input.stdin === undefined ? Stream.empty : Stream.make(encoder.encode(input.stdin)),
              endOnDone: true,
            },
          }),
        );
        const [, , exitCode] = yield* Effect.all(
          [
            Stream.runForEach(child.stdout, (chunk) => Effect.sync(() => stdout.push(chunk))),
            Stream.runForEach(child.stderr, (chunk) => Effect.sync(() => stderr.push(chunk))),
            child.exitCode,
          ],
          { concurrency: "unbounded" },
        );
        return Number(exitCode);
      }),
    ).pipe(Effect.mapError((cause) => new MachineTransportError({ operation: "ssh", cause })));
    // Closing the scope at the timeout kills ssh, which ends the remote command with it.
    const exitCode = yield* run.pipe(Effect.timeoutOption(Duration.millis(input.timeoutMs)));
    return {
      exitCode: Option.getOrNull(exitCode),
      stdout: stdout.bytes(),
      stderr: new TextDecoder().decode(stderr.bytes()),
      stdoutTruncated: stdout.truncated,
      stderrTruncated: stderr.truncated,
    } satisfies SshRunResult;
  });

  // `ssh -W` connects its stdin and stdout to host:port as the machine sees it. Unlike `-L` it
  // needs no local port, so nothing else on this computer can reach the forwarded display.
  const tunnel = Effect.fn("MachineTransport.tunnel")(function* (
    input: TunnelInput,
    handlers: TunnelHandlers,
  ) {
    const runFork = Effect.runForkWith(yield* Effect.context<never>());
    const scope = yield* Scope.make();
    const outgoing = yield* Queue.unbounded<Uint8Array>();
    const target =
      input.host.includes(":") && !input.host.startsWith("[")
        ? `[${input.host}]:${input.port}`
        : `${input.host}:${input.port}`;
    const child = yield* spawner
      .spawn(
        ChildProcess.make(
          sshCommand,
          [...input.invocation.args, "-W", target, "--", input.invocation.destination],
          {
            extendEnv: true,
            forceKillAfter: "1 second",
            stdin: { stream: Stream.fromQueue(outgoing), endOnDone: true },
          },
        ),
      )
      .pipe(
        Effect.provideService(Scope.Scope, scope),
        Effect.mapError((cause) => new MachineTransportError({ operation: "ssh", cause })),
        Effect.onError(() => Scope.close(scope, Exit.void)),
      );
    let stderr = "";
    let closed = false;
    const finish = (reason: string) => {
      if (closed) return;
      closed = true;
      Queue.shutdownUnsafe(outgoing);
      handlers.onClose(reason);
      runFork(Scope.close(scope, Exit.void));
    };
    yield* Effect.forkIn(
      Effect.all(
        [
          Stream.runForEach(child.stdout, (chunk) => Effect.sync(() => handlers.onData(chunk))),
          Stream.runForEach(child.stderr, (chunk) =>
            Effect.sync(() => {
              stderr = (stderr + new TextDecoder().decode(chunk)).slice(-2000);
            }),
          ),
        ],
        { concurrency: "unbounded", discard: true },
      ).pipe(
        Effect.andThen(child.exitCode),
        Effect.match({
          onFailure: () => finish(stderr.trim() ? sshFailureLine(stderr) : "ssh ended."),
          onSuccess: (code) =>
            finish(
              stderr.trim() ? sshFailureLine(stderr) : `ssh exited with code ${Number(code)}.`,
            ),
        }),
      ),
      scope,
    );
    return {
      write: (bytes: Uint8Array) => {
        if (!closed) Queue.offerUnsafe(outgoing, bytes);
      },
      close: () => finish("Closed."),
    } satisfies Tunnel;
  });

  const sendWakePacket = Effect.fn("MachineTransport.sendWakePacket")(function* (
    target: MagicPacketTarget,
  ) {
    // A few copies: UDP may drop one, and some NICs listen only in short windows.
    for (let copy = 0; copy < 3; copy++) {
      if (copy > 0) yield* Effect.sleep(Duration.millis(100));
      yield* Effect.tryPromise({
        try: () => sendUdpBroadcast(target),
        catch: (cause) => new MachineTransportError({ operation: "wake-on-lan", cause }),
      });
    }
  });

  return MachineTransport.of({ sshCommand, ssh, tunnel, sendWakePacket });
});

export const layer = Layer.effect(MachineTransport, make);
