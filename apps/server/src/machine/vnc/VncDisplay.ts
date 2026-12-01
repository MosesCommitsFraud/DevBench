import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schedule from "effect/Schedule";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";

import type { SshInvocation } from "../machineCommands.ts";
import * as MachineTransport from "../MachineTransport.ts";
import { type PngImage, rgbToPng } from "../screenshotImage.ts";
import type { InputStep, Size } from "./inputPlan.ts";
import { RfbClient } from "./RfbClient.ts";

/** Where a display is, as the machine sees it, and the VNC password ("" for none). */
export interface DisplayTarget {
  readonly invocation: SshInvocation;
  readonly host: string;
  readonly port: number;
  readonly password: string;
}

export class VncDisplayError extends Schema.TaggedError<VncDisplayError>()("VncDisplayError", {
  reason: Schema.String,
}) {
  override get message(): string {
    return this.reason;
  }
}

export interface DisplayCapture extends PngImage {
  /** The update count the pixels are from. */
  readonly seq: number;
}

export interface DisplayFrame {
  readonly seq: number;
  /** Null when nothing changed after `after`. */
  readonly capture: DisplayCapture | null;
  readonly screen: Size;
}

/** Closes a display connection nobody used for this long. */
const IDLE_TIMEOUT_MS = 2 * 60_000;
const CONNECT_TIMEOUT = Duration.seconds(20);
const FIRST_FRAME_TIMEOUT_MS = 10_000;

interface Session {
  readonly client: RfbClient;
  lastUsedAt: number;
}

export class VncDisplay extends Context.Service<
  VncDisplay,
  {
    /**
     * The screen as it is now: asks for changes and waits up to `settleMs` for them, so a
     * capture right after input shows its effect.
     */
    readonly capture: (
      key: string,
      open: Effect.Effect<DisplayTarget, VncDisplayError>,
      options: { readonly maxEdge: number; readonly settleMs: number },
    ) => Effect.Effect<DisplayCapture, VncDisplayError>;
    /** For a live view: a frame newer than `after`, waiting up to `waitMs` for one. */
    readonly frame: (
      key: string,
      open: Effect.Effect<DisplayTarget, VncDisplayError>,
      options: { readonly after: number; readonly waitMs: number; readonly maxEdge: number },
    ) => Effect.Effect<DisplayFrame, VncDisplayError>;
    readonly screenSize: (
      key: string,
      open: Effect.Effect<DisplayTarget, VncDisplayError>,
    ) => Effect.Effect<Size, VncDisplayError>;
    readonly send: (
      key: string,
      open: Effect.Effect<DisplayTarget, VncDisplayError>,
      steps: ReadonlyArray<InputStep>,
    ) => Effect.Effect<void, VncDisplayError>;
    readonly close: (key: string) => Effect.Effect<void>;
  }
>()("devbench/machine/vnc/VncDisplay") {}

const make = Effect.gen(function* () {
  const transport = yield* MachineTransport.MachineTransport;
  const sessions = new Map<string, Session>();
  // Opening is rare and slow; one at a time keeps two callers from opening the same display.
  const opening = yield* Semaphore.make(1);

  const connect = Effect.fn("VncDisplay.connect")(function* (target: DisplayTarget) {
    let client: RfbClient | undefined;
    const tunnel = yield* transport
      .tunnel(
        { invocation: target.invocation, host: target.host, port: target.port },
        {
          onData: (bytes) => client?.receive(bytes),
          onClose: (reason) => client?.end(reason),
        },
      )
      .pipe(
        Effect.mapError(
          () =>
            new VncDisplayError({
              reason: "Could not start ssh. Install the OpenSSH client where DevBench runs.",
            }),
        ),
      );
    const rfb = new RfbClient(tunnel, { password: target.password });
    client = rfb;
    yield* Effect.tryPromise({
      try: () => rfb.ready,
      catch: (error) =>
        new VncDisplayError({ reason: error instanceof Error ? error.message : String(error) }),
    }).pipe(
      Effect.timeoutOrElse({
        duration: CONNECT_TIMEOUT,
        orElse: () =>
          Effect.fail(
            new VncDisplayError({
              reason: `The VNC display at ${target.host}:${target.port} did not answer in time.`,
            }),
          ),
      }),
      Effect.onError(() => Effect.sync(() => rfb.close())),
    );
    return rfb;
  });

  const session = Effect.fn("VncDisplay.session")(function* (
    key: string,
    open: Effect.Effect<DisplayTarget, VncDisplayError>,
  ) {
    const now = yield* Clock.currentTimeMillis;
    const existing = sessions.get(key);
    if (existing !== undefined && existing.client.closedReason === null) {
      existing.lastUsedAt = now;
      return existing.client;
    }
    return yield* opening.withPermit(
      Effect.gen(function* () {
        const current = sessions.get(key);
        if (current !== undefined && current.client.closedReason === null) return current.client;
        sessions.delete(key);
        const client = yield* connect(yield* open);
        sessions.set(key, { client, lastUsedAt: yield* Clock.currentTimeMillis });
        yield* Effect.logInfo("Opened a VNC display.", { key });
        return client;
      }),
    );
  });

  /** True once an update after `after` arrived; false at the timeout or when the connection ends. */
  const waitFor = (client: RfbClient, after: number, timeoutMs: number) =>
    Effect.callback<boolean>((resume) => {
      const settled = () => client.seq > after || client.closedReason !== null;
      if (settled()) return resume(Effect.succeed(client.seq > after));
      const off = client.onChange(() => {
        if (!settled()) return;
        off();
        resume(Effect.succeed(client.seq > after));
      });
      return Effect.sync(off);
    }).pipe(
      Effect.timeoutOption(Duration.millis(timeoutMs)),
      Effect.map(Option.getOrElse(() => false)),
    );

  const encode = (client: RfbClient, maxEdge: number, level: number) =>
    Effect.sync((): DisplayCapture => ({
      ...rgbToPng(client.framebuffer.toRgb(), maxEdge, level),
      seq: client.seq,
    }));

  const firstFrame = Effect.fn("VncDisplay.firstFrame")(function* (client: RfbClient) {
    if (client.seq > 0) return;
    if (!(yield* waitFor(client, 0, FIRST_FRAME_TIMEOUT_MS))) {
      return yield* new VncDisplayError({
        reason: client.closedReason ?? "The VNC display sent no picture in time.",
      });
    }
  });

  const capture = Effect.fn("VncDisplay.capture")(function* (
    key: string,
    open: Effect.Effect<DisplayTarget, VncDisplayError>,
    options: { readonly maxEdge: number; readonly settleMs: number },
  ) {
    const client = yield* session(key, open);
    yield* firstFrame(client);
    const before = client.seq;
    client.requestUpdate(true);
    yield* waitFor(client, before, options.settleMs);
    return yield* encode(client, options.maxEdge, 6);
  });

  const frame = Effect.fn("VncDisplay.frame")(function* (
    key: string,
    open: Effect.Effect<DisplayTarget, VncDisplayError>,
    options: { readonly after: number; readonly waitMs: number; readonly maxEdge: number },
  ) {
    const client = yield* session(key, open);
    yield* firstFrame(client);
    if (client.seq <= options.after) {
      client.requestUpdate(true);
      yield* waitFor(client, options.after, options.waitMs);
    }
    if (client.closedReason !== null) {
      return yield* new VncDisplayError({ reason: client.closedReason });
    }
    const screen = { width: client.framebuffer.width, height: client.framebuffer.height };
    if (client.seq <= options.after) return { seq: client.seq, capture: null, screen };
    // A live view favours speed over size; it is replaced a moment later.
    const captured = yield* encode(client, options.maxEdge, 1);
    // Keep one request outstanding so the next change is on its way before the next poll.
    client.requestUpdate(true);
    return { seq: captured.seq, capture: captured, screen } satisfies DisplayFrame;
  });

  const screenSize = Effect.fn("VncDisplay.screenSize")(function* (
    key: string,
    open: Effect.Effect<DisplayTarget, VncDisplayError>,
  ) {
    const client = yield* session(key, open);
    yield* firstFrame(client);
    return { width: client.framebuffer.width, height: client.framebuffer.height };
  });

  const send = Effect.fn("VncDisplay.send")(function* (
    key: string,
    open: Effect.Effect<DisplayTarget, VncDisplayError>,
    steps: ReadonlyArray<InputStep>,
  ) {
    const client = yield* session(key, open);
    for (const step of steps) {
      if (step.type === "wait") {
        yield* Effect.sleep(Duration.millis(step.ms));
        continue;
      }
      yield* Effect.try({
        try: () =>
          step.type === "pointer"
            ? client.pointer(step.x, step.y, step.buttons)
            : client.key(step.keysym, step.down),
        catch: (error) =>
          new VncDisplayError({ reason: error instanceof Error ? error.message : String(error) }),
      });
    }
  });

  const close = (key: string) =>
    Effect.sync(() => {
      sessions.get(key)?.client.close();
      sessions.delete(key);
    });

  yield* Effect.addFinalizer(() =>
    Effect.sync(() => {
      for (const entry of sessions.values()) entry.client.close();
      sessions.clear();
    }),
  );

  yield* Effect.gen(function* () {
    const now = yield* Clock.currentTimeMillis;
    for (const [key, entry] of sessions) {
      if (entry.client.closedReason !== null || now - entry.lastUsedAt > IDLE_TIMEOUT_MS) {
        entry.client.close();
        sessions.delete(key);
        yield* Effect.logInfo("Closed an idle VNC display.", { key });
      }
    }
  }).pipe(Effect.repeat(Schedule.spaced(Duration.seconds(30))), Effect.forkScoped);

  return VncDisplay.of({ capture, frame, screenSize, send, close });
});

export const layer = Layer.effect(VncDisplay, make);
