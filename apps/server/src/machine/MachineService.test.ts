import { type MachineAgentAccess, type MachineConfig, MachineError } from "@devbench/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as TestClock from "effect/testing/TestClock";

import * as ServerSettings from "../serverSettings.ts";
import * as MachineService from "./MachineService.ts";
import * as MachineTransport from "./MachineTransport.ts";

const NONE: MachineAgentAccess = { see: false, exec: false, power: false };
const agent: MachineService.MachineActor = { kind: "agent", threadId: "thread-1" };

const machine = (agentAccess: Partial<MachineAgentAccess>): MachineConfig => ({
  id: "server",
  label: "Server",
  ssh: { target: "admin@192.0.2.10" },
  wakeOnLan: { mac: "00:00:5E:00:53:01", broadcast: "192.0.2.255" },
  vms: [
    {
      id: "win",
      label: "Windows",
      domain: "win11",
      guest: { os: "windows", address: "192.0.2.20" },
    },
  ],
  agentAccess: { ...NONE, ...agentAccess },
});

const STATUS = "host|server\nos|Ubuntu\nup|60\nvirsh|ok\nvm|win11|running\n";
const PPM = new Uint8Array([...new TextEncoder().encode("P6 1 1 255\n"), 1, 2, 3]);

/** Answers each ssh run by what it asks for, and remembers every call it got. */
const makeTransport = (options: { readonly online?: () => boolean } = {}) => {
  const calls: Array<{ readonly destination: string; readonly command: string }> = [];
  const packets: Array<string> = [];
  const transport = MachineTransport.MachineTransport.of({
    sshCommand: "ssh",
    ssh: (input) =>
      Effect.sync(() => {
        calls.push({ destination: input.invocation.destination, command: input.command });
        if (options.online !== undefined && !options.online()) {
          return {
            exitCode: 255,
            stdout: new Uint8Array(),
            stderr: "ssh: connect to host 192.0.2.10 port 22: Connection timed out",
            stdoutTruncated: false,
            stderrTruncated: false,
          };
        }
        const stdout = input.command.includes("screenshot")
          ? PPM
          : new TextEncoder().encode(input.command === "sh -s" ? STATUS : "done\n");
        return { exitCode: 0, stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false };
      }),
    sendWakePacket: (target) => Effect.sync(() => void packets.push(target.address)),
  });
  return { calls, packets, transport };
};

const run = <A, E>(
  machines: ReadonlyArray<MachineConfig>,
  body: (machines: MachineService.MachineService["Service"]) => Effect.Effect<A, E>,
  transport = makeTransport(),
) =>
  MachineService.MachineService.pipe(
    Effect.flatMap(body),
    Effect.provide(
      MachineService.layer.pipe(
        Layer.provide(ServerSettings.layerTest({ machines })),
        Layer.provide(Layer.succeed(MachineTransport.MachineTransport, transport.transport)),
        Layer.orDie,
      ),
    ),
  );

type Operation = (
  machines: MachineService.MachineService["Service"],
) => Effect.Effect<unknown, MachineError>;

const OPERATIONS: ReadonlyArray<readonly [string, keyof MachineAgentAccess, Operation]> = [
  ["status", "see", (m) => m.status("server", agent)],
  ["vm list", "see", (m) => m.vmList("server", agent)],
  ["vm screenshot", "see", (m) => m.vmScreenshot("server", "win", agent)],
  ["exec", "exec", (m) => m.exec("server", { actor: agent, command: "uptime", timeoutSecs: 5 })],
  [
    "exec in a guest",
    "exec",
    (m) => m.exec("server", { actor: agent, command: "ver", vm: "win", timeoutSecs: 5 }),
  ],
  ["wake", "power", (m) => m.wake("server", { actor: agent, waitSecs: 0 })],
  ["vm start", "power", (m) => m.vmAction("server", "win", { actor: agent, action: "start" })],
];

describe("MachineService agent permissions", () => {
  it.effect.each(OPERATIONS)(
    "%s needs %s and reaches the machine only with it",
    ([, permission, operation]) =>
      Effect.gen(function* () {
        const others = { see: true, exec: true, power: true, [permission]: false };
        const denied = makeTransport();
        const error = yield* Effect.flip(
          run([machine(others)], (m) => Effect.asVoid(operation(m)), denied),
        );
        expect(error.kind).toBe("permission-denied");
        expect(error.reason).toContain("Settings > Machines");
        expect(denied.calls).toEqual([]);
        expect(denied.packets).toEqual([]);

        const allowed = makeTransport();
        yield* run([machine({ [permission]: true })], operation, allowed);
        expect(allowed.calls.length + allowed.packets.length).toBeGreaterThan(0);
      }),
  );

  it.effect("hides a machine that allows agents nothing, but not from the user", () =>
    Effect.gen(function* () {
      const listed = yield* run([machine({})], (m) => m.list({ actor: agent }));
      expect(listed.machines).toEqual([]);
      const error = yield* Effect.flip(run([machine({})], (m) => m.status("server", agent)));
      expect(error.kind).toBe("not-found");
      const status = yield* run([machine({})], (m) => m.status("Server", MachineService.userActor));
      expect(status.reachability).toBe("online");
      expect(status.vms).toEqual([
        { domain: "win11", vmId: "win", label: "Windows", state: "running" },
      ]);
    }),
  );

  it.effect("asks the user before an agent shuts down, reboots or forces off a VM", () =>
    Effect.gen(function* () {
      const asked: Array<string> = [];
      const transport = makeTransport();
      const declined = yield* Effect.flip(
        run(
          [machine({ power: true })],
          (m) =>
            m.vmAction("server", "Windows", {
              actor: agent,
              action: "destroy",
              confirm: ({ state }) =>
                Effect.sync(() => void asked.push(state)).pipe(
                  Effect.andThen(Effect.fail(declinedError)),
                ),
            }),
          transport,
        ),
      );
      expect(declined).toBe(declinedError);
      expect(asked).toEqual(["vm-destroy:server:win"]);
      expect(transport.calls).toEqual([]);

      const unasked = yield* Effect.flip(
        run([machine({ power: true })], (m) =>
          m.vmAction("server", "win", { actor: agent, action: "shutdown" }),
        ),
      );
      expect(unasked.kind).toBe("declined");

      const started = makeTransport();
      yield* run(
        [machine({ power: true })],
        (m) =>
          m.vmAction("server", "win", {
            actor: agent,
            action: "start",
            confirm: () => Effect.die("start is not confirmed"),
          }),
        started,
      );
      expect(started.calls[0]?.command).toBe("virsh -c 'qemu:///system' start 'win11'");
    }),
  );
});

const declinedError = new MachineError({ kind: "declined", reason: "No." });

describe("MachineService.wake", () => {
  it.effect("sends the magic packet and waits until SSH answers", () =>
    Effect.gen(function* () {
      let awake = false;
      const transport = makeTransport({ online: () => awake });
      const fiber = yield* Effect.forkChild(
        run(
          [machine({ power: true, see: true })],
          (m) => m.wake("server", { actor: agent, waitSecs: 60 }),
          transport,
        ),
      );
      yield* TestClock.adjust("5 seconds");
      expect(transport.packets).toEqual(["192.0.2.255"]);
      awake = true;
      yield* TestClock.adjust("5 seconds");
      const result = yield* Fiber.join(fiber);
      expect(result.online).toBe(true);
      expect(result.waitedSecs).toBe(10);
      expect(result.status?.reachability).toBe("online");
    }),
  );

  it.effect("says when a machine has no Wake-on-LAN address", () =>
    Effect.gen(function* () {
      const { wakeOnLan: _, ...noWake } = machine({ power: true });
      const error = yield* Effect.flip(
        run([noWake], (m) => m.wake("server", { actor: agent, waitSecs: 0 })),
      );
      expect(error.kind).toBe("not-configured");
    }),
  );
});
