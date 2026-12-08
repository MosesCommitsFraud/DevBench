import { type MachineAgentAccess, type MachineConfig, MachineError } from "@devbench/contracts";
import * as SecretResolver from "@devbench/secret-provider-core/server/SecretResolver";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";

import * as ServerSettings from "../serverSettings.ts";
import { windowsScriptCommand } from "./machineCommands.ts";
import * as MachineService from "./MachineService.ts";
import * as MachineTransport from "./MachineTransport.ts";
import type { InputStep } from "./vnc/inputPlan.ts";
import * as VncDisplay from "./vnc/VncDisplay.ts";

const NONE: MachineAgentAccess = { see: false, exec: false, power: false, control: false };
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
      display: { mode: "libvirt", password: "" },
    },
  ],
  agentAccess: { ...NONE, ...agentAccess },
});

const STATUS = "host|server\nos|Ubuntu\nup|60\nvirsh|ok\nvm|win11|running\n";
const PPM = new Uint8Array([...new TextEncoder().encode("P6 1 1 255\n"), 1, 2, 3]);

/** Answers each ssh run by what it asks for, and remembers every call it got. */
const makeTransport = (
  options: {
    readonly online?: () => boolean;
    readonly answer?: (command: string, stdin: string) => Partial<MachineTransport.SshRunResult>;
  } = {},
) => {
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
        return {
          exitCode: 0,
          stdout,
          stderr: "",
          stdoutTruncated: false,
          stderrTruncated: false,
          ...options.answer?.(input.command, input.stdin ?? ""),
        };
      }),
    tunnel: () => Effect.die("The tests use a fake VNC display."),
    sendWakePacket: (target) => Effect.sync(() => void packets.push(target.address)),
  });
  return { calls, packets, transport };
};

/** A VNC display whose screen is 1920x1080 and whose captures are scaled to half of it. */
const makeDisplay = (options: { readonly fail?: string } = {}) => {
  const sent: Array<ReadonlyArray<InputStep>> = [];
  let captures = 0;
  const failure = () => new VncDisplay.VncDisplayError({ reason: options.fail ?? "" });
  const display = VncDisplay.VncDisplay.of({
    capture: () =>
      options.fail !== undefined
        ? Effect.fail(failure())
        : Effect.sync(() => {
            captures++;
            return {
              png: new Uint8Array([1]),
              width: 960,
              height: 540,
              screen: { width: 1920, height: 1080 },
              seq: captures,
            };
          }),
    frame: () => Effect.succeed({ seq: 1, capture: null, screen: { width: 1920, height: 1080 } }),
    screenSize: () =>
      options.fail !== undefined
        ? Effect.fail(failure())
        : Effect.succeed({ width: 1920, height: 1080 }),
    send: (_key, _open, steps) => Effect.sync(() => void sent.push(steps)),
    close: () => Effect.void,
  });
  return { display, sent, captures: () => captures };
};

const secrets = SecretResolver.SecretResolver.of({
  label: (provider) => Effect.succeed(provider),
  read: (references) => Effect.succeed(references.map(() => undefined)),
  invalidate: () => Effect.void,
});

const run = <A, E>(
  machines: ReadonlyArray<MachineConfig>,
  body: (machines: MachineService.MachineService["Service"]) => Effect.Effect<A, E>,
  transport = makeTransport(),
  display = makeDisplay(),
) =>
  MachineService.MachineService.pipe(
    Effect.flatMap(body),
    Effect.provide(
      MachineService.layer.pipe(
        Layer.provide(ServerSettings.layerTest({ machines })),
        Layer.provide(Layer.succeed(MachineTransport.MachineTransport, transport.transport)),
        Layer.provide(Layer.succeed(VncDisplay.VncDisplay, display.display)),
        Layer.provide(Layer.succeed(SecretResolver.SecretResolver, secrets)),
        Layer.orDie,
      ),
    ),
  );

const click = { type: "click", x: 100, y: 50 } as const;

type Operation = (
  machines: MachineService.MachineService["Service"],
) => Effect.Effect<unknown, MachineError>;

const OPERATIONS: ReadonlyArray<readonly [string, keyof MachineAgentAccess, Operation]> = [
  ["status", "see", (m) => m.status("server", agent)],
  ["vm list", "see", (m) => m.vmList("server", agent)],
  ["vm screenshot", "see", (m) => m.capture("server", "win", agent)],
  [
    "vm act",
    "control",
    (m) => m.input("server", "win", { actor: agent, actions: [click], capture: false }),
  ],
  ["exec", "exec", (m) => m.exec("server", { actor: agent, command: "uptime", timeoutSecs: 5 })],
  [
    "exec in a guest",
    "exec",
    (m) => m.exec("server", { actor: agent, command: "ver", vm: "win", timeoutSecs: 5 }),
  ],
  ["read file", "exec", (m) => m.readFile("server", { actor: agent, path: "a.txt" })],
  [
    "write file",
    "exec",
    (m) => m.writeFile("server", { actor: agent, path: "a.txt", content: "x" }),
  ],
  ["wake", "power", (m) => m.wake("server", { actor: agent, waitSecs: 0 })],
  [
    "machine shutdown",
    "power",
    (m) => m.power("server", { actor: agent, action: "shutdown", confirm: () => Effect.void }),
  ],
  ["vm start", "power", (m) => m.vmAction("server", "win", { actor: agent, action: "start" })],
];

describe("MachineService agent permissions", () => {
  it.effect.each(OPERATIONS)(
    "%s needs %s and reaches the machine only with it",
    ([, permission, operation]) =>
      Effect.gen(function* () {
        const others = { see: true, exec: true, power: true, control: true, [permission]: false };
        const denied = makeTransport();
        const deniedDisplay = makeDisplay();
        const error = yield* Effect.flip(
          run([machine(others)], (m) => Effect.asVoid(operation(m)), denied, deniedDisplay),
        );
        expect(error.kind).toBe("permission-denied");
        expect(error.reason).toContain("Settings > Machines");
        expect(denied.calls).toEqual([]);
        expect(denied.packets).toEqual([]);
        expect(deniedDisplay.sent).toEqual([]);
        expect(deniedDisplay.captures()).toBe(0);

        const allowed = makeTransport();
        const allowedDisplay = makeDisplay();
        yield* run([machine({ [permission]: true })], operation, allowed, allowedDisplay);
        expect(
          allowed.calls.length +
            allowed.packets.length +
            allowedDisplay.sent.length +
            allowedDisplay.captures(),
        ).toBeGreaterThan(0);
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
        { domain: "win11", vmId: "win", label: "Windows", state: "running", guestAnswered: true },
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

const power = (answer: Partial<MachineTransport.SshRunResult>) =>
  run(
    [machine({})],
    (m) => m.power("server", { actor: MachineService.userActor, action: "shutdown" }),
    makeTransport({
      answer: (_command, stdin) => (stdin.includes("systemctl poweroff") ? answer : {}),
    }),
  );
const leaving = new TextEncoder().encode("devbench-power-now\n");

describe("MachineService.power", () => {
  it.effect("asks the user before an agent powers a machine", () =>
    Effect.gen(function* () {
      const transport = makeTransport();
      const error = yield* Effect.flip(
        run(
          [machine({ power: true })],
          (m) => m.power("server", { actor: agent, action: "reboot" }),
          transport,
        ),
      );
      expect(error.kind).toBe("declined");
      expect(transport.calls).toEqual([]);
    }),
  );

  it.effect("counts the connection going down with the machine as done", () =>
    power({ exitCode: 255, stdout: leaving, stderr: "Connection to server closed." }),
  );

  it.effect("says when a VM keeps the machine on, and when sudo is missing", () =>
    Effect.gen(function* () {
      const kept = yield* Effect.flip(
        power({ exitCode: 7, stdout: new Uint8Array(), stderr: "Still running: win11" }),
      );
      expect(kept.reason).toContain("stays on");
      expect(kept.reason).toContain("win11");
      const refused = yield* Effect.flip(
        power({ exitCode: 1, stdout: leaving, stderr: "Interactive authentication required." }),
      );
      expect(refused.reason).toContain("sudo");
    }),
  );
});

describe("MachineService guests", () => {
  const base = machine({ exec: true, see: true });
  const unaddressed: MachineConfig = {
    ...base,
    vms: [{ ...base.vms[0]!, guest: { os: "windows" }, display: { mode: "guest", password: "" } }],
  };

  it.effect("asks libvirt for a guest's address when the settings have none", () =>
    Effect.gen(function* () {
      const transport = makeTransport({
        answer: (command) =>
          command.includes("domifaddr") ? { stdout: new TextEncoder().encode("192.0.2.77\n") } : {},
      });
      yield* run(
        [unaddressed],
        (m) => m.exec("server", { actor: agent, command: "ver", vm: "win", timeoutSecs: 5 }),
        transport,
      );
      expect(transport.calls.at(-1)).toEqual({
        destination: "192.0.2.77",
        command: windowsScriptCommand,
      });

      const none = yield* Effect.flip(
        run([unaddressed], (m) =>
          m.exec("server", { actor: agent, command: "ver", vm: "win", timeoutSecs: 5 }),
        ),
      );
      expect(none.reason).toContain("no address");
    }),
  );

  it.effect("captures the machine's own desktop only when one is set up", () =>
    Effect.gen(function* () {
      const missing = yield* Effect.flip(run([base], (m) => m.capture("server", undefined, agent)));
      expect(missing.kind).toBe("not-configured");
      const shot = yield* run([{ ...base, display: { port: 5901, password: "" } }], (m) =>
        m.capture("server", undefined, agent),
      );
      expect(shot.vmId).toBeUndefined();
      expect(shot.source).toBe("vnc");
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

describe("MachineService.changes", () => {
  it.effect("checks watched machines by itself and follows one that shuts down", () =>
    Effect.gen(function* () {
      let online = true;
      const transport = makeTransport({ online: () => online });
      yield* run(
        [machine({})],
        (m) =>
          Effect.gen(function* () {
            const seen: Array<string> = [];
            yield* m.changes({ live: false }).pipe(
              Stream.runForEach(({ machines: [entry] }) =>
                Effect.sync(() => {
                  seen.push(`${entry?.status?.reachability ?? "none"} ${entry?.activity ?? "-"}`);
                }),
              ),
              Effect.forkChild,
            );
            yield* TestClock.adjust("2 seconds");
            expect(seen.at(-1)).toBe("online -");
            yield* m.power("server", { actor: MachineService.userActor, action: "shutdown" });
            yield* TestClock.adjust("4 seconds");
            expect(seen.at(-1)).toBe("online stopping");
            online = false;
            yield* TestClock.adjust("5 seconds");
            expect(seen.at(-1)).toBe("offline -");
            online = true;
            yield* TestClock.adjust("12 seconds");
            expect(seen.at(-1)).toBe("online -");
          }),
        transport,
      );
    }),
  );

  it.effect("stops showing an action that failed", () =>
    Effect.gen(function* () {
      const transport = makeTransport({ answer: () => ({ exitCode: 1, stderr: "no" }) });
      const list = yield* run(
        [machine({})],
        (m) =>
          Effect.flip(
            m.vmAction("server", "win", { actor: MachineService.userActor, action: "start" }),
          ).pipe(Effect.andThen(m.list({ actor: MachineService.userActor }))),
        transport,
      );
      expect(list.machines[0]?.vms[0]?.activity).toBeUndefined();
    }),
  );

  it.effect("asks a VNC server for its greeting only once", () =>
    Effect.gen(function* () {
      const scripts: Array<string> = [];
      const transport = makeTransport({
        answer: (command, stdin) => {
          if (command !== "sh -s") return {};
          scripts.push(stdin);
          return { stdout: new TextEncoder().encode("host|server\nvnc|5901\n") };
        },
      });
      yield* run(
        [machine({})],
        (m) => Effect.repeat(m.status("server", MachineService.userActor), { times: 1 }),
        transport,
      );
      expect(scripts[0]).not.toContain("5901");
      expect(scripts[1]).toContain('case " 5901 "');
    }),
  );
});

describe("MachineService screen", () => {
  it.effect("takes screenshots over VNC, and with virsh when the display fails or is missing", () =>
    Effect.gen(function* () {
      const vnc = makeTransport();
      const shot = yield* run(
        [machine({ see: true })],
        (m) => m.capture("server", "win", agent),
        vnc,
      );
      expect(shot.source).toBe("vnc");
      expect(vnc.calls).toEqual([]);

      const fallback = makeTransport();
      const fallen = yield* run(
        [machine({ see: true })],
        (m) => m.capture("server", "win", agent),
        fallback,
        makeDisplay({ fail: "The VNC server did not accept the password." }),
      );
      expect(fallen.source).toBe("libvirt");
      expect(fallen.screen).toEqual({ width: 1, height: 1 });
      expect(fallback.calls[0]?.command).toContain("screenshot 'win11'");

      const plain = machine({ see: true, control: true });
      const { display: _, ...noDisplay } = plain.vms[0]!;
      const without = { ...plain, vms: [noDisplay] };
      const virsh = makeTransport();
      const shotWithout = yield* run([without], (m) => m.capture("server", "win", agent), virsh);
      expect(shotWithout.source).toBe("libvirt");
      const error = yield* Effect.flip(
        run([without], (m) =>
          m.input("server", "win", { actor: agent, actions: [click], capture: true }),
        ),
      );
      expect(error.kind).toBe("not-configured");
    }),
  );

  it.effect("maps an agent's coordinates from its last screenshot to the screen", () =>
    Effect.gen(function* () {
      const display = makeDisplay();
      const result = yield* run(
        [machine({ see: true, control: true })],
        (m) =>
          m
            .capture("server", "win", agent)
            .pipe(
              Effect.andThen(
                m.input("server", "win", { actor: agent, actions: [click], capture: true }),
              ),
            ),
        makeTransport(),
        display,
      );
      const pointers = display.sent[0]!.filter((step) => step.type === "pointer");
      expect(pointers[0]).toEqual({ type: "pointer", x: 200, y: 100, buttons: 0 });
      expect(pointers[1]).toEqual({ type: "pointer", x: 200, y: 100, buttons: 1 });
      expect(result.screenshot?.width).toBe(960);
    }),
  );

  it.effect("returns no screenshot after acting unless agents may also see the machine", () =>
    Effect.gen(function* () {
      const result = yield* run([machine({ control: true })], (m) =>
        m.input("server", "win", { actor: agent, actions: [click], capture: true }),
      );
      expect(result.actions).toBe(1);
      expect(result.screenshot).toBeUndefined();
    }),
  );

  it.effect(
    "refuses an agent's input while a viewer holds control, and a viewer's without it",
    () =>
      Effect.gen(function* () {
        const display = makeDisplay();
        yield* run(
          [machine({ control: true })],
          (m) =>
            Effect.gen(function* () {
              const target = { machineId: "server", vmId: "win", viewerId: "viewer-1" };
              const refused = yield* Effect.flip(
                m.displayInput({ ...target, viewerId: "viewer-2", events: [] }),
              );
              expect(refused.kind).toBe("declined");
              expect(yield* m.displayControl({ ...target, take: true })).toEqual({
                kind: "user",
                viewerId: "viewer-1",
              });
              const blocked = yield* Effect.flip(
                m.input("server", "win", { actor: agent, actions: [click], capture: false }),
              );
              expect(blocked.kind).toBe("declined");
              expect(blocked.reason).toContain("taken control");
              yield* m.displayInput({
                ...target,
                events: [
                  { type: "pointer", x: 5, y: 6, buttons: 1 },
                  { type: "key", key: "Enter", down: true },
                  { type: "key", key: "Unidentified", down: true },
                ],
              });
              expect(display.sent.at(-1)).toEqual([
                { type: "pointer", x: 5, y: 6, buttons: 1 },
                { type: "key", keysym: 0xff0d, down: true },
              ]);
              expect(yield* m.displayControl({ ...target, take: false })).toEqual({ kind: "none" });
              yield* m.input("server", "win", { actor: agent, actions: [click], capture: false });
              const frame = yield* m.displayFrame({ ...target, after: 0 });
              expect(frame.controller).toEqual({ kind: "agent", threadId: "thread-1" });
            }),
          makeTransport(),
          display,
        );
      }),
  );
});

describe("MachineService local models", () => {
  const LSPCI = [
    "pci|0000:01:00.0 VGA compatible controller [0300]: Example GPU Corp Model X [1234:5678] (rev a1)",
    "pci|\tKernel driver in use: nvidia",
  ].join("\n");
  const HOSTDEV = [
    "hostdev|win11|    <hostdev mode='subsystem' type='pci' managed='yes'>",
    "hostdev|win11|      <source>",
    "hostdev|win11|        <address domain='0x0000' bus='0x01' slot='0x00' function='0x0'/>",
    "hostdev|win11|      </source>",
    "hostdev|win11|    </hostdev>",
  ].join("\n");
  const withModels = (agentAccess: Partial<MachineAgentAccess> = {}): MachineConfig => ({
    ...machine(agentAccess),
    localModels: [
      {
        id: "small",
        label: "Small model",
        startCommand: "llm start small",
        stopCommand: "llm stop",
      },
      { id: "big", label: "Big model", startCommand: "llm start big", stopCommand: "llm stop" },
    ],
  });
  /** A machine whose VM `win11` passes the GPU through; `ready` is the model answering. */
  const gpuMachine = (state: { vm: "running" | "shut off"; ready?: string | undefined }) =>
    makeTransport({
      answer: (command, stdin) => {
        if (command === "sh -s" && stdin.includes("lspci")) {
          const health = ["small", "big"]
            .map((id) => `model|${id}|${state.ready === id ? "ok" : "down"}`)
            .join("\n");
          return {
            stdout: new TextEncoder().encode(
              `host|server\nos|Ubuntu\nup|60\nvirsh|ok\nvm|win11|${state.vm}\n${LSPCI}\n${HOSTDEV}\n${health}\n`,
            ),
          };
        }
        if (command.startsWith("llm stop")) state.ready = undefined;
        if (command.startsWith("virsh") && command.includes(" start ")) state.vm = "running";
        return {};
      },
    });

  it.effect("reports the GPU owner, the VMs needing it and the ready model", () =>
    Effect.gen(function* () {
      const result = yield* run(
        [withModels({ see: true })],
        (m) => m.localModels("server", agent),
        gpuMachine({ vm: "shut off", ready: "big" }),
      );
      expect(result.gpuOwner).toEqual({ kind: "host", driver: "nvidia" });
      expect(result.gpuVms).toEqual([{ id: "win", label: "Windows", state: "shut-off" }]);
      expect(result.models.map((model) => [model.id, model.state, model.endpoint])).toEqual([
        ["small", "stopped", "http://127.0.0.1:8080/v1"],
        ["big", "ready", "http://127.0.0.1:8080/v1"],
      ]);
    }),
  );

  it.effect("refuses to start a model while a VM holds the GPU", () =>
    Effect.gen(function* () {
      const transport = gpuMachine({ vm: "running" });
      const error = yield* Effect.flip(
        run(
          [withModels()],
          (m) =>
            m.localModelAction("server", "small", {
              actor: MachineService.userActor,
              action: "start",
            }),
          transport,
        ),
      );
      expect(error.kind).toBe("invalid-request");
      expect(error.reason).toContain("Windows has the GPU now");
      expect(transport.calls.some((call) => call.command.startsWith("llm"))).toBe(false);
    }),
  );

  it.effect("stops the running model before starting another", () =>
    Effect.gen(function* () {
      const transport = gpuMachine({ vm: "shut off", ready: "big" });
      yield* run(
        [withModels()],
        (m) =>
          m
            .localModelAction("server", "Small model", {
              actor: MachineService.userActor,
              action: "start",
            })
            .pipe(Effect.andThen(TestClock.adjust("1 second"))),
        transport,
      );
      const commands = transport.calls
        .map((call) => call.command)
        .filter((command) => command.startsWith("llm"));
      expect(commands).toEqual(["llm stop", "llm start small"]);
    }),
  );

  it.effect("stops a running model before starting a VM that needs the GPU", () =>
    Effect.gen(function* () {
      const transport = gpuMachine({ vm: "shut off", ready: "small" });
      yield* run(
        [withModels({ power: true })],
        (m) => m.vmAction("server", "win", { actor: agent, action: "start" }),
        transport,
      );
      const commands = transport.calls
        .map((call) => call.command)
        .filter((command) => command.startsWith("llm") || command.startsWith("virsh"));
      expect(commands).toEqual(["llm stop", "virsh -c 'qemu:///system' start 'win11'"]);
    }),
  );

  it.effect("lets agents list models only with see, and start or stop them only with power", () =>
    Effect.gen(function* () {
      const denied = gpuMachine({ vm: "shut off" });
      const listError = yield* Effect.flip(
        run([withModels({ power: true })], (m) => m.localModels("server", agent), denied),
      );
      expect(listError.kind).toBe("permission-denied");
      const startError = yield* Effect.flip(
        run(
          [withModels({ see: true })],
          (m) => m.localModelAction("server", "small", { actor: agent, action: "start" }),
          denied,
        ),
      );
      expect(startError.kind).toBe("permission-denied");
      expect(denied.calls).toEqual([]);
    }),
  );

  it.effect("keeps a start command's failure for the user to see", () =>
    Effect.gen(function* () {
      const transport = makeTransport({
        answer: (command) =>
          command.startsWith("llm start")
            ? {
                exitCode: 2,
                stdout: new TextEncoder().encode(
                  '{"ok":false,"error":"gpu_in_vm","message":"The GPU is in a VM."}\n',
                ),
              }
            : {},
      });
      const list = yield* run(
        [withModels()],
        (m) =>
          m
            .localModelAction("server", "small", {
              actor: MachineService.userActor,
              action: "start",
            })
            .pipe(
              Effect.andThen(TestClock.adjust("1 second")),
              Effect.andThen(m.list({ actor: MachineService.userActor })),
            ),
        transport,
      );
      const small = list.machines[0]?.localModels.find((model) => model.id === "small");
      expect(small?.activity).toBeUndefined();
      expect(small?.failure).toBe("Small model did not start: The GPU is in a VM.");
    }),
  );
});
