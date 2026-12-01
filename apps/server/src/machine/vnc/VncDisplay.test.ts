import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as MachineTransport from "../MachineTransport.ts";
import * as VncDisplay from "./VncDisplay.ts";

const WIDTH = 4;
const HEIGHT = 2;

/**
 * A VNC server on the far end of a fake tunnel: RFB 3.8 without a password, a 4x2 screen of one
 * colour that it sends whole for a full request and again when `change` repaints it.
 */
const makeServer = () => {
  let tunnels = 0;
  const received: Array<ReadonlyArray<number>> = [];
  let send: (bytes: Uint8Array) => void = () => undefined;
  let pendingIncremental = false;
  let colour = [10, 20, 30];
  let stage: "version" | "security" | "init" | "messages" = "version";
  let buffer: Array<number> = [];

  const update = () => {
    const out = new Uint8Array(4 + 12 + WIDTH * HEIGHT * 4);
    const view = new DataView(out.buffer);
    view.setUint16(2, 1);
    view.setUint16(8, WIDTH);
    view.setUint16(10, HEIGHT);
    for (let pixel = 0; pixel < WIDTH * HEIGHT; pixel++) {
      out.set([colour[2]!, colour[1]!, colour[0]!, 0], 16 + pixel * 4);
    }
    send(out);
  };

  const take = (count: number) => buffer.splice(0, count);

  const handle = () => {
    for (;;) {
      if (stage === "version") {
        if (buffer.length < 12) return;
        take(12);
        stage = "security";
        send(Uint8Array.of(1, 1));
      } else if (stage === "security") {
        if (buffer.length < 1) return;
        take(1);
        stage = "init";
        send(Uint8Array.of(0, 0, 0, 0));
      } else if (stage === "init") {
        if (buffer.length < 1) return;
        take(1);
        stage = "messages";
        const init = new Uint8Array(24);
        new DataView(init.buffer).setUint16(0, WIDTH);
        new DataView(init.buffer).setUint16(2, HEIGHT);
        send(init);
      } else {
        const type = buffer[0];
        const size =
          type === 0
            ? 20
            : type === 2
              ? 4 + ((buffer[2]! << 8) | buffer[3]!) * 4
              : type === 3
                ? 10
                : type === 4
                  ? 8
                  : 6;
        if (buffer.length < size || (type === 2 && buffer.length < 4)) return;
        const message = take(size);
        received.push(message);
        if (type === 3) {
          if (message[1] === 0) update();
          else pendingIncremental = true;
        }
      }
    }
  };

  const transport = MachineTransport.MachineTransport.of({
    sshCommand: "ssh",
    ssh: () => Effect.die("not used"),
    sendWakePacket: () => Effect.die("not used"),
    tunnel: (_input, handlers) =>
      Effect.sync(() => {
        tunnels++;
        send = (bytes) => queueMicrotask(() => handlers.onData(bytes));
        send(new TextEncoder().encode("RFB 003.008\n"));
        return {
          write: (bytes) => {
            buffer = [...buffer, ...bytes];
            handle();
          },
          close: () => undefined,
        };
      }),
  });

  return {
    transport,
    received,
    tunnels: () => tunnels,
    change: (next: ReadonlyArray<number>) => {
      colour = [...next];
      if (pendingIncremental) {
        pendingIncremental = false;
        update();
      }
    },
  };
};

const target = Effect.succeed({
  invocation: { args: [], destination: "admin@192.0.2.10" },
  host: "127.0.0.1",
  port: 5900,
  password: "",
});

const withDisplay = <A, E>(
  server: ReturnType<typeof makeServer>,
  body: (display: VncDisplay.VncDisplay["Service"]) => Effect.Effect<A, E>,
) =>
  VncDisplay.VncDisplay.pipe(
    Effect.flatMap(body),
    Effect.provide(
      VncDisplay.layer.pipe(
        Layer.provide(Layer.succeed(MachineTransport.MachineTransport, server.transport)),
      ),
    ),
  );

describe("VncDisplay", () => {
  it.live("connects once, captures the screen and sends input over the same connection", () =>
    Effect.gen(function* () {
      const server = makeServer();
      yield* withDisplay(server, (display) =>
        Effect.gen(function* () {
          const shot = yield* display.capture("vm", target, { maxEdge: 1600, settleMs: 20 });
          expect(shot.screen).toEqual({ width: WIDTH, height: HEIGHT });
          expect([shot.width, shot.height]).toEqual([WIDTH, HEIGHT]);
          expect(shot.seq).toBe(1);

          yield* display.send("vm", target, [
            { type: "pointer", x: 3, y: 1, buttons: 1 },
            { type: "key", keysym: 0xff0d, down: true },
          ]);
          expect(server.received.filter((message) => message[0] === 5)).toEqual([
            [5, 1, 0, 3, 0, 1],
          ]);
          expect(server.received.filter((message) => message[0] === 4)).toEqual([
            [4, 1, 0, 0, 0, 0, 0xff, 0x0d],
          ]);
          expect(yield* display.screenSize("vm", target)).toEqual({ width: 4, height: 2 });
          expect(server.tunnels()).toBe(1);
        }),
      );
    }),
  );

  it.live("sends a live view's frame only when the screen changed", () =>
    Effect.gen(function* () {
      const server = makeServer();
      yield* withDisplay(server, (display) =>
        Effect.gen(function* () {
          const first = yield* display.frame("vm", target, { after: -1, waitMs: 0, maxEdge: 800 });
          expect(first.capture).not.toBeNull();
          const unchanged = yield* display.frame("vm", target, {
            after: first.seq,
            waitMs: 30,
            maxEdge: 800,
          });
          expect(unchanged.capture).toBeNull();
          expect(unchanged.seq).toBe(first.seq);
          server.change([200, 0, 0]);
          const changed = yield* display.frame("vm", target, {
            after: first.seq,
            waitMs: 1000,
            maxEdge: 800,
          });
          expect(changed.seq).toBeGreaterThan(first.seq);
          expect(changed.capture).not.toBeNull();
        }),
      );
    }),
  );

  it.live("explains a display that cannot be reached", () =>
    Effect.gen(function* () {
      const server = makeServer();
      const error = yield* Effect.flip(
        withDisplay(server, (display) =>
          display.capture(
            "vm",
            Effect.fail(new VncDisplay.VncDisplayError({ reason: "No display." })),
            { maxEdge: 1600, settleMs: 0 },
          ),
        ),
      );
      expect(error.reason).toBe("No display.");
      expect(server.tunnels()).toBe(0);
    }),
  );
});
