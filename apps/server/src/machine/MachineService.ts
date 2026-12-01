import {
  type MachineAgentPermission,
  type MachineConfig,
  MachineError,
  type MachineExecResult,
  type MachineListEntry,
  type MachineListResult,
  type MachineStatus,
  type MachineToolVmListResult,
  type MachineVmAction,
  type MachineVmConfig,
  type MachineWakeResult,
  isMachineError,
  machineAllowsAgents,
} from "@devbench/contracts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Ref from "effect/Ref";

import * as ServerSettings from "../serverSettings.ts";
import {
  guestSsh,
  isOfflineSshFailure,
  machineSsh,
  parseStatusOutput,
  screenshotCommand,
  sshFailureLine,
  statusScript,
  vmActionCommand,
  vmStatuses,
} from "./machineCommands.ts";
import * as MachineTransport from "./MachineTransport.ts";
import { screenshotToPng } from "./screenshotImage.ts";
import { magicPacketTarget } from "./wakeOnLan.ts";

/** Who asks. Agents are held to each machine's `agentAccess`; the user is not. */
export type MachineActor =
  | { readonly kind: "user" }
  | { readonly kind: "agent"; readonly threadId: string };

export const userActor: MachineActor = { kind: "user" };

/**
 * Asks the user before a destructive power action. It fails to stop the action: when the user
 * declines, or when the question goes out with this call's answer and the call must end.
 */
export type MachineConfirm = (input: {
  readonly state: string;
  readonly question: string;
}) => Effect.Effect<void, MachineError>;

export interface MachineScreenshot {
  readonly machineId: string;
  readonly vmId: string;
  readonly png: Uint8Array;
  readonly width: number;
  readonly height: number;
}

const EXEC_OUTPUT_LIMIT = 100 * 1024;
const STATUS_OUTPUT_LIMIT = 256 * 1024;
const SCREENSHOT_LIMIT = 64 * 1024 * 1024;
const WAKE_POLL_INTERVAL = Duration.seconds(5);
/** Shutdown and reboot are requests a guest may refuse; destroy cuts power. All three end work. */
const CONFIRMED_VM_ACTIONS: ReadonlySet<MachineVmAction> = new Set([
  "shutdown",
  "reboot",
  "destroy",
]);

const PERMISSION_TEXT: Readonly<Record<MachineAgentPermission, string>> = {
  see: "see the status and screen of",
  exec: "run commands on",
  power: "wake, start or stop VMs on",
};

export class MachineService extends Context.Service<
  MachineService,
  {
    readonly list: (input: {
      readonly actor: MachineActor;
      readonly refresh?: boolean;
    }) => Effect.Effect<MachineListResult, MachineError>;
    readonly status: (
      machine: string,
      actor: MachineActor,
    ) => Effect.Effect<MachineStatus, MachineError>;
    /** Checks a machine that may not be saved yet; nothing is cached. */
    readonly testConnection: (machine: MachineConfig) => Effect.Effect<MachineStatus, MachineError>;
    readonly wake: (
      machine: string,
      input: { readonly actor: MachineActor; readonly waitSecs: number },
    ) => Effect.Effect<MachineWakeResult, MachineError>;
    readonly exec: (
      machine: string,
      input: {
        readonly actor: MachineActor;
        readonly command: string;
        readonly vm?: string | undefined;
        readonly timeoutSecs: number;
      },
    ) => Effect.Effect<MachineExecResult, MachineError>;
    readonly vmList: (
      machine: string,
      actor: MachineActor,
    ) => Effect.Effect<MachineToolVmListResult, MachineError>;
    readonly vmAction: (
      machine: string,
      vm: string,
      input: {
        readonly actor: MachineActor;
        readonly action: MachineVmAction;
        readonly confirm?: MachineConfirm | undefined;
      },
    ) => Effect.Effect<MachineStatus, MachineError>;
    readonly vmScreenshot: (
      machine: string,
      vm: string,
      actor: MachineActor,
    ) => Effect.Effect<MachineScreenshot, MachineError>;
  }
>()("devbench/machine/MachineService") {}

const visibleTo = (actor: MachineActor, machine: MachineConfig) =>
  actor.kind === "user" || machineAllowsAgents(machine);

const listed = (machines: ReadonlyArray<MachineConfig>) =>
  machines.length === 0
    ? "none"
    : machines.map((machine) => `${machine.label} (${machine.id})`).join(", ");

function findMachine(
  machines: ReadonlyArray<MachineConfig>,
  selector: string,
  actor: MachineActor,
): MachineConfig | MachineError {
  const visible = machines.filter((machine) => visibleTo(actor, machine));
  const wanted = selector.trim();
  const exact = visible.find((machine) => machine.id === wanted);
  if (exact) return exact;
  const named = visible.filter((machine) => machine.label.toLowerCase() === wanted.toLowerCase());
  if (named.length === 1) return named[0]!;
  return new MachineError({
    kind: "not-found",
    reason:
      named.length > 1
        ? `Several machines are named ${wanted}; pass one id: ${listed(named)}.`
        : actor.kind === "agent"
          ? `No machine ${wanted} that agents may use. Machines: ${listed(visible)}. The user allows agents per machine in Settings > Machines.`
          : `No machine ${wanted}.`,
  });
}

function findVm(machine: MachineConfig, selector: string): MachineVmConfig | MachineError {
  const wanted = selector.trim();
  const vm =
    machine.vms.find((candidate) => candidate.id === wanted) ??
    machine.vms.find((candidate) => candidate.domain === wanted) ??
    machine.vms.find((candidate) => candidate.label.toLowerCase() === wanted.toLowerCase());
  if (vm) return vm;
  return new MachineError({
    kind: "not-found",
    machineId: machine.id,
    reason: `${machine.label} has no VM ${wanted} in DevBench's settings. VMs: ${
      machine.vms.length === 0
        ? "none"
        : machine.vms.map((candidate) => `${candidate.label} (${candidate.id})`).join(", ")
    }.`,
  });
}

/** An agent may act only as far as the user allowed on this machine. */
function checkAgentAccess(
  machine: MachineConfig,
  permission: MachineAgentPermission,
  actor: MachineActor,
): MachineError | undefined {
  if (actor.kind === "user" || machine.agentAccess[permission]) return undefined;
  return new MachineError({
    kind: "permission-denied",
    machineId: machine.id,
    reason: `The user has not allowed agents to ${PERMISSION_TEXT[permission]} ${machine.label}. Only they can allow it, in Settings > Machines.`,
  });
}

const fromResult = <A>(value: A | MachineError) =>
  isMachineError(value) ? Effect.fail(value) : Effect.succeed(value);

const unreachable = (machine: MachineConfig, stderr: string) =>
  new MachineError({
    kind: "unreachable",
    machineId: machine.id,
    reason: `${machine.label} did not answer over SSH: ${sshFailureLine(stderr)}${
      machine.wakeOnLan === undefined ? "" : " It may be asleep; wake it first."
    }`,
  });

const make = Effect.gen(function* () {
  const settings = yield* ServerSettings.ServerSettingsService;
  const transport = yield* MachineTransport.MachineTransport;
  const statuses = yield* Ref.make<ReadonlyMap<string, MachineStatus>>(new Map());

  const failed = (machine: MachineConfig, reason: string) =>
    new MachineError({ kind: "failed", machineId: machine.id, reason });

  const ssh = (input: MachineTransport.SshRunInput, machine: MachineConfig) =>
    transport.ssh(input).pipe(
      Effect.tapError((cause) =>
        Effect.logWarning("Could not run ssh for a machine.", { machineId: machine.id, cause }),
      ),
      Effect.mapError(() =>
        failed(machine, "Could not start ssh. Install the OpenSSH client where DevBench runs."),
      ),
    );

  const configured = Effect.fn("MachineService.configured")(function* (
    selector: string,
    actor: MachineActor,
    permission: MachineAgentPermission | undefined,
  ) {
    const all = yield* settings.getSettings.pipe(
      Effect.mapError(
        () => new MachineError({ kind: "failed", reason: "Could not read DevBench's settings." }),
      ),
    );
    const machine = yield* fromResult(findMachine(all.machines, selector, actor));
    if (permission !== undefined) {
      const denied = checkAgentAccess(machine, permission, actor);
      if (denied) return yield* denied;
    }
    return machine;
  });

  const record = (actor: MachineActor, machine: MachineConfig, action: string, fields = {}) =>
    Effect.logInfo("Machine action.", {
      machineId: machine.id,
      action,
      actor: actor.kind,
      ...(actor.kind === "agent" ? { threadId: actor.threadId } : {}),
      ...fields,
    });

  const probe = Effect.fn("MachineService.probe")(function* (machine: MachineConfig) {
    const checkedAt = yield* Clock.currentTimeMillis;
    const result = yield* ssh(
      {
        invocation: machineSsh(machine, 5),
        command: "sh -s",
        stdin: statusScript(machine),
        timeoutMs: 20_000,
        maxOutputBytes: STATUS_OUTPUT_LIMIT,
      },
      machine,
    );
    const base = { machineId: machine.id, checkedAt };
    if (result.exitCode === null) {
      return {
        ...base,
        reachability: "error",
        reason: "The status check did not finish in time.",
        vms: vmStatuses(machine, [], false),
      } satisfies MachineStatus;
    }
    if (result.exitCode !== 0) {
      return {
        ...base,
        reachability:
          result.exitCode === 255 && isOfflineSshFailure(result.stderr) ? "offline" : "error",
        reason: sshFailureLine(result.stderr),
        vms: vmStatuses(machine, [], false),
      } satisfies MachineStatus;
    }
    const parsed = parseStatusOutput(new TextDecoder().decode(result.stdout));
    return {
      ...base,
      reachability: "online",
      host: parsed.host,
      libvirt: parsed.libvirt,
      vms: vmStatuses(machine, parsed.domains, parsed.libvirt.available),
    } satisfies MachineStatus;
  });

  const refresh = Effect.fn("MachineService.refresh")(function* (machine: MachineConfig) {
    const status = yield* probe(machine);
    yield* Ref.update(statuses, (current) => new Map(current).set(machine.id, status));
    return status;
  });

  const list = Effect.fn("MachineService.list")(function* (input: {
    readonly actor: MachineActor;
    readonly refresh?: boolean;
  }) {
    const all = yield* settings.getSettings.pipe(
      Effect.mapError(
        () => new MachineError({ kind: "failed", reason: "Could not read DevBench's settings." }),
      ),
    );
    const machines = all.machines.filter((machine) => visibleTo(input.actor, machine));
    const seen = (machine: MachineConfig) =>
      checkAgentAccess(machine, "see", input.actor) === undefined;
    if (input.refresh === true) {
      yield* Effect.forEach(machines.filter(seen), refresh, { concurrency: 4, discard: true });
    }
    const cached = yield* Ref.get(statuses);
    return {
      machines: machines.map((machine): MachineListEntry => ({
        id: machine.id,
        label: machine.label,
        wakeOnLan: machine.wakeOnLan !== undefined,
        agentAccess: machine.agentAccess,
        vms: machine.vms.map((vm) => ({
          id: vm.id,
          label: vm.label,
          domain: vm.domain,
          ...(vm.guest === undefined ? {} : { guestOs: vm.guest.os }),
        })),
        status: seen(machine) ? (cached.get(machine.id) ?? null) : null,
      })),
    } satisfies MachineListResult;
  });

  const status = Effect.fn("MachineService.status")(function* (
    selector: string,
    actor: MachineActor,
  ) {
    return yield* refresh(yield* configured(selector, actor, "see"));
  });

  const testConnection = Effect.fn("MachineService.testConnection")(function* (
    machine: MachineConfig,
  ) {
    return yield* probe(machine);
  });

  const wake = Effect.fn("MachineService.wake")(function* (
    selector: string,
    input: { readonly actor: MachineActor; readonly waitSecs: number },
  ) {
    const machine = yield* configured(selector, input.actor, "power");
    if (machine.wakeOnLan === undefined) {
      return yield* new MachineError({
        kind: "not-configured",
        machineId: machine.id,
        reason: `${machine.label} has no Wake-on-LAN MAC address in Settings > Machines.`,
      });
    }
    const target = magicPacketTarget(machine.wakeOnLan);
    yield* transport.sendWakePacket(target).pipe(
      Effect.tapError((cause) =>
        Effect.logWarning("Could not send a Wake-on-LAN packet.", {
          machineId: machine.id,
          cause,
        }),
      ),
      Effect.mapError(() =>
        failed(
          machine,
          `Could not send the Wake-on-LAN packet to ${target.address}:${target.port} from the machine running DevBench.`,
        ),
      ),
    );
    yield* record(input.actor, machine, "wake", { waitSecs: input.waitSecs });
    const started = yield* Clock.currentTimeMillis;
    const deadline = started + input.waitSecs * 1000;
    while ((yield* Clock.currentTimeMillis) < deadline) {
      yield* Effect.sleep(WAKE_POLL_INTERVAL);
      const answer = yield* ssh(
        {
          invocation: machineSsh(machine, 4),
          command: "true",
          timeoutMs: 15_000,
          maxOutputBytes: 4096,
        },
        machine,
      );
      if (answer.exitCode === 0) {
        const now = yield* Clock.currentTimeMillis;
        yield* Effect.logInfo("Machine woke.", {
          machineId: machine.id,
          waitedSecs: Math.round((now - started) / 1000),
        });
        return {
          online: true,
          waitedSecs: Math.round((now - started) / 1000),
          status: yield* refresh(machine),
        } satisfies MachineWakeResult;
      }
    }
    const now = yield* Clock.currentTimeMillis;
    return {
      online: false,
      waitedSecs: Math.round((now - started) / 1000),
      status: null,
    } satisfies MachineWakeResult;
  });

  const exec = Effect.fn("MachineService.exec")(function* (
    selector: string,
    input: {
      readonly actor: MachineActor;
      readonly command: string;
      readonly vm?: string | undefined;
      readonly timeoutSecs: number;
    },
  ) {
    const machine = yield* configured(selector, input.actor, "exec");
    const vm = input.vm === undefined ? undefined : yield* fromResult(findVm(machine, input.vm));
    const invocation =
      vm === undefined ? machineSsh(machine) : guestSsh(transport.sshCommand, machine, vm);
    if (invocation === null) {
      return yield* new MachineError({
        kind: "not-configured",
        machineId: machine.id,
        reason: `${vm?.label ?? "This VM"} has no guest SSH address in Settings > Machines, so commands cannot run inside it.`,
      });
    }
    yield* record(input.actor, machine, "exec", {
      ...(vm === undefined ? {} : { vmId: vm.id }),
      commandLength: input.command.length,
    });
    const started = yield* Clock.currentTimeMillis;
    const result = yield* ssh(
      {
        invocation,
        command: input.command,
        timeoutMs: input.timeoutSecs * 1000,
        maxOutputBytes: EXEC_OUTPUT_LIMIT,
      },
      machine,
    );
    if (result.exitCode === 255 && isOfflineSshFailure(result.stderr)) {
      return yield* unreachable(machine, result.stderr);
    }
    return {
      exitCode: result.exitCode,
      stdout: new TextDecoder().decode(result.stdout),
      stderr: result.stderr,
      stdoutTruncated: result.stdoutTruncated,
      stderrTruncated: result.stderrTruncated,
      timedOut: result.exitCode === null,
      durationMs: (yield* Clock.currentTimeMillis) - started,
    } satisfies MachineExecResult;
  });

  const vmList = Effect.fn("MachineService.vmList")(function* (
    selector: string,
    actor: MachineActor,
  ) {
    const machine = yield* configured(selector, actor, "see");
    const current = yield* refresh(machine);
    const states = new Map(current.vms.map((vm) => [vm.domain, vm.state]));
    return {
      machineId: machine.id,
      reachability: current.reachability,
      vms: machine.vms.map((vm) => ({
        id: vm.id,
        label: vm.label,
        domain: vm.domain,
        state: states.get(vm.domain) ?? "unknown",
        ...(vm.guest === undefined ? {} : { guestOs: vm.guest.os }),
        exec: vm.guest?.address !== undefined,
      })),
    } satisfies MachineToolVmListResult;
  });

  const vmAction = Effect.fn("MachineService.vmAction")(function* (
    selector: string,
    vmSelector: string,
    input: {
      readonly actor: MachineActor;
      readonly action: MachineVmAction;
      readonly confirm?: MachineConfirm | undefined;
    },
  ) {
    const machine = yield* configured(selector, input.actor, "power");
    const vm = yield* fromResult(findVm(machine, vmSelector));
    if (input.actor.kind === "agent" && CONFIRMED_VM_ACTIONS.has(input.action)) {
      if (input.confirm === undefined) {
        return yield* new MachineError({
          kind: "declined",
          machineId: machine.id,
          reason: `Only the user can ${input.action} ${vm.label} from here; ask them to do it in DevBench.`,
        });
      }
      yield* input.confirm({
        state: `vm-${input.action}:${machine.id}:${vm.id}`,
        question: `An agent wants to ${input.action === "destroy" ? "force off (destroy)" : input.action} the VM ${vm.label} on ${machine.label}.`,
      });
    }
    yield* record(input.actor, machine, `vm-${input.action}`, { vmId: vm.id });
    const result = yield* ssh(
      {
        invocation: machineSsh(machine),
        command: vmActionCommand(machine, vm, input.action),
        timeoutMs: 60_000,
        maxOutputBytes: 16 * 1024,
      },
      machine,
    );
    if (result.exitCode === 255 && isOfflineSshFailure(result.stderr)) {
      return yield* unreachable(machine, result.stderr);
    }
    if (result.exitCode !== 0) {
      return yield* failed(
        machine,
        `virsh ${input.action} ${vm.domain} failed: ${sshFailureLine(result.stderr)}`,
      );
    }
    return yield* refresh(machine);
  });

  const vmScreenshot = Effect.fn("MachineService.vmScreenshot")(function* (
    selector: string,
    vmSelector: string,
    actor: MachineActor,
  ) {
    const machine = yield* configured(selector, actor, "see");
    const vm = yield* fromResult(findVm(machine, vmSelector));
    const result = yield* ssh(
      {
        invocation: machineSsh(machine),
        command: screenshotCommand(machine, vm),
        timeoutMs: 60_000,
        maxOutputBytes: SCREENSHOT_LIMIT,
      },
      machine,
    );
    if (result.exitCode === 255 && isOfflineSshFailure(result.stderr)) {
      return yield* unreachable(machine, result.stderr);
    }
    if (result.exitCode !== 0) {
      return yield* failed(
        machine,
        result.exitCode === null
          ? `The screenshot of ${vm.label} did not arrive in time.`
          : `virsh screenshot ${vm.domain} failed: ${sshFailureLine(result.stderr)} Is the VM running?`,
      );
    }
    if (result.stdoutTruncated) {
      return yield* failed(machine, `The screenshot of ${vm.label} is too large.`);
    }
    const image = yield* Effect.try({
      try: () => screenshotToPng(result.stdout),
      catch: () =>
        failed(machine, `The screenshot of ${vm.label} is not an image DevBench can read.`),
    });
    yield* record(actor, machine, "vm-screenshot", { vmId: vm.id });
    return { machineId: machine.id, vmId: vm.id, ...image } satisfies MachineScreenshot;
  });

  return MachineService.of({
    list,
    status,
    testConnection,
    wake,
    exec,
    vmList,
    vmAction,
    vmScreenshot,
  });
});

export const layer = Layer.effect(MachineService, make);
