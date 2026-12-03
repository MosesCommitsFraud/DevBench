import {
  DEFAULT_GUEST_VNC_PORT,
  type MachineAgentPermission,
  type MachineConfig,
  type MachineDisplayController,
  type MachineDisplayFrame,
  type MachineDisplayInputEvent,
  MachineError,
  type MachineExecResult,
  type MachineInputAction,
  type MachineListEntry,
  type MachineListResult,
  type MachinePowerAction,
  type MachineStatus,
  type MachineToolVmListResult,
  type MachineVmAction,
  type MachineVmConfig,
  type MachineWakeResult,
  isMachineError,
  machineAllowsAgents,
} from "@devbench/contracts";
import * as SecretResolver from "@devbench/secret-provider-core/server/SecretResolver";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Ref from "effect/Ref";

import { requireSettingsSecret } from "../secrets/settingsSecretValue.ts";
import * as ServerSettings from "../serverSettings.ts";
import {
  POWER_MARKER,
  guestAddressCommand,
  guestSsh,
  isOfflineSshFailure,
  linuxGuestScript,
  machineSsh,
  parseGuestAddress,
  parseResources,
  parseStatusOutput,
  parseVncDisplay,
  powerScript,
  screenshotCommand,
  sshFailureLine,
  statusScript,
  vmActionCommand,
  vmStatuses,
  vncDisplayCommand,
  windowsGuestCommand,
} from "./machineCommands.ts";
import * as MachineTransport from "./MachineTransport.ts";
import { MAX_SCREENSHOT_EDGE, screenshotToPng } from "./screenshotImage.ts";
import { DisplayControl } from "./vnc/displayControl.ts";
import { type CaptureScale, type InputStep, planActions, scaleFor } from "./vnc/inputPlan.ts";
import { keyKeysym } from "./vnc/keysyms.ts";
import * as VncDisplay from "./vnc/VncDisplay.ts";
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
  /** Unset for the machine's own desktop. */
  readonly vmId?: string;
  readonly png: Uint8Array;
  readonly width: number;
  readonly height: number;
  /** The VM's screen size; the screenshot may be scaled down from it. */
  readonly screen: { readonly width: number; readonly height: number };
  /** `vnc` when it came from the VM's VNC display, `libvirt` from `virsh screenshot`. */
  readonly source: "vnc" | "libvirt";
}

export interface MachineInputResult {
  readonly machineId: string;
  readonly vmId?: string;
  readonly actions: number;
  /** Unset when not asked for, or when the agent may not see the machine. */
  readonly screenshot?: MachineScreenshot;
}

const EXEC_OUTPUT_LIMIT = 100 * 1024;
const STATUS_OUTPUT_LIMIT = 256 * 1024;
const SCREENSHOT_LIMIT = 64 * 1024 * 1024;
const WAKE_POLL_INTERVAL = Duration.seconds(5);
const POWER_TIMEOUT_MS = 150_000;
const GUEST_STATUS_TIMEOUT_MS = 12_000;
/** Shutdown and reboot are requests a guest may refuse; destroy cuts power. All three end work. */
const CONFIRMED_VM_ACTIONS: ReadonlySet<MachineVmAction> = new Set([
  "shutdown",
  "reboot",
  "destroy",
]);

const PERMISSION_TEXT: Readonly<Record<MachineAgentPermission, string>> = {
  see: "see the status and screen of",
  exec: "run commands on",
  power: "wake, restart, shut down, or start or stop VMs on",
  control: "use the mouse and keyboard on",
};

/** How long a capture waits for the screen to redraw: longer right after input. */
const CAPTURE_SETTLE_MS = 250;
const ACTED_SETTLE_MS = 700;
/** How long a live view's frame request waits for the screen to change. */
const FRAME_WAIT_MS = 1500;
const DEFAULT_FRAME_EDGE = 1920;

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
    /** Shuts the machine's running VMs down, then powers it off or restarts it. */
    readonly power: (
      machine: string,
      input: {
        readonly actor: MachineActor;
        readonly action: MachinePowerAction;
        readonly confirm?: MachineConfirm | undefined;
      },
    ) => Effect.Effect<void, MachineError>;
    readonly vmAction: (
      machine: string,
      vm: string,
      input: {
        readonly actor: MachineActor;
        readonly action: MachineVmAction;
        readonly confirm?: MachineConfirm | undefined;
      },
    ) => Effect.Effect<MachineStatus, MachineError>;
    /**
     * Over VNC when a display is set up, else a VM's with `virsh screenshot`. Without a VM, the
     * machine's own desktop.
     */
    readonly capture: (
      machine: string,
      vm: string | undefined,
      actor: MachineActor,
    ) => Effect.Effect<MachineScreenshot, MachineError>;
    /**
     * Mouse and keyboard on a VNC display. Coordinates are pixels of its last capture, scaled
     * back to the screen.
     */
    readonly input: (
      machine: string,
      vm: string | undefined,
      input: {
        readonly actor: MachineActor;
        readonly actions: ReadonlyArray<MachineInputAction>;
        readonly capture: boolean;
      },
    ) => Effect.Effect<MachineInputResult, MachineError>;
    /** The user's live view; agents watch through `capture`. */
    readonly displayFrame: (input: {
      readonly machineId: string;
      readonly vmId?: string | undefined;
      readonly viewerId: string;
      readonly after?: number | undefined;
      readonly maxEdge?: number | undefined;
    }) => Effect.Effect<MachineDisplayFrame, MachineError>;
    /** Raw input from the viewer holding control, in screen pixels. */
    readonly displayInput: (input: {
      readonly machineId: string;
      readonly vmId?: string | undefined;
      readonly viewerId: string;
      readonly events: ReadonlyArray<MachineDisplayInputEvent>;
    }) => Effect.Effect<void, MachineError>;
    readonly displayControl: (input: {
      readonly machineId: string;
      readonly vmId?: string | undefined;
      readonly viewerId: string;
      readonly take: boolean;
    }) => Effect.Effect<MachineDisplayController, MachineError>;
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

/** A screen to watch or drive: a VM's, or without one the machine's own desktop. */
interface Screen {
  readonly machine: MachineConfig;
  readonly vm: MachineVmConfig | undefined;
  readonly key: string;
  readonly label: string;
}

const screenOf = (machine: MachineConfig, vm: MachineVmConfig | undefined): Screen => ({
  machine,
  vm,
  key: vm === undefined ? machine.id : `${machine.id}/${vm.id}`,
  label: vm === undefined ? machine.label : vm.label,
});

const screenIds = ({ machine, vm }: Screen) => ({
  machineId: machine.id,
  ...(vm === undefined ? {} : { vmId: vm.id }),
});

const screenDisplay = ({ machine, vm }: Screen) =>
  vm === undefined ? machine.display : vm.display;

const make = Effect.gen(function* () {
  const settings = yield* ServerSettings.ServerSettingsService;
  const transport = yield* MachineTransport.MachineTransport;
  const secrets = yield* SecretResolver.SecretResolver;
  const displays = yield* VncDisplay.VncDisplay;
  const statuses = yield* Ref.make<ReadonlyMap<string, MachineStatus>>(new Map());
  const control = new DisplayControl();
  // The last capture of each VM, to map an agent's screenshot coordinates to its screen.
  const captures = new Map<string, CaptureScale>();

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

  /** The guest's SSH, asking libvirt for an address the settings leave out; null without one. */
  const guestInvocation = Effect.fn("MachineService.guestInvocation")(function* (
    machine: MachineConfig,
    vm: MachineVmConfig,
  ) {
    if (vm.guest === undefined || vm.guest.address !== undefined) {
      return guestSsh(transport.sshCommand, machine, vm);
    }
    const result = yield* ssh(
      {
        invocation: machineSsh(machine),
        command: guestAddressCommand(machine, vm),
        timeoutMs: 20_000,
        maxOutputBytes: 4096,
      },
      machine,
    );
    if (result.exitCode === 255 && isOfflineSshFailure(result.stderr)) {
      return yield* unreachable(machine, result.stderr);
    }
    const address = parseGuestAddress(new TextDecoder().decode(result.stdout));
    if (address === undefined) {
      return yield* failed(
        machine,
        `libvirt knows no address for ${vm.label}. Is it running? Otherwise enter its address in Settings > Machines.`,
      );
    }
    return guestSsh(transport.sshCommand, machine, vm, 10, address);
  });

  /** What a running guest says it uses, which libvirt cannot see; undefined when it does not answer. */
  const guestResources = Effect.fn("MachineService.guestResources")(function* (
    machine: MachineConfig,
    vm: MachineVmConfig,
    address: string | undefined,
  ) {
    const invocation = guestSsh(transport.sshCommand, machine, vm, 5, address);
    if (invocation === null) return undefined;
    const result = yield* ssh(
      {
        invocation,
        ...(vm.guest?.os === "windows"
          ? { command: windowsGuestCommand }
          : { command: "sh -s", stdin: linuxGuestScript }),
        timeoutMs: GUEST_STATUS_TIMEOUT_MS,
        maxOutputBytes: STATUS_OUTPUT_LIMIT,
      },
      machine,
    ).pipe(Effect.orElseSucceed(() => null));
    if (result === null || result.exitCode !== 0) return undefined;
    return parseResources(new TextDecoder().decode(result.stdout));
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
    const vms = yield* Effect.forEach(
      vmStatuses(machine, parsed.domains, parsed.libvirt.available),
      (entry) =>
        Effect.gen(function* () {
          const vm = machine.vms.find((candidate) => candidate.id === entry.vmId);
          if (vm === undefined || entry.state !== "running") return entry;
          const inside = yield* guestResources(machine, vm, entry.address);
          return inside === undefined || Object.keys(inside).length === 0
            ? entry
            : { ...entry, resources: { ...entry.resources, ...inside } };
        }),
      { concurrency: 4 },
    );
    return {
      ...base,
      reachability: "online",
      host: parsed.host,
      libvirt: parsed.libvirt,
      vms,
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
        display: machine.display !== undefined,
        agentAccess: machine.agentAccess,
        vms: machine.vms.map((vm) => ({
          id: vm.id,
          label: vm.label,
          domain: vm.domain,
          ...(vm.guest === undefined ? {} : { guestOs: vm.guest.os }),
          display: vm.display !== undefined,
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
    const invocation = vm === undefined ? machineSsh(machine) : yield* guestInvocation(machine, vm);
    if (invocation === null) {
      return yield* new MachineError({
        kind: "not-configured",
        machineId: machine.id,
        reason: `${vm?.label ?? "This VM"} has no guest access in Settings > Machines, so commands cannot run inside it.`,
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
        exec: vm.guest !== undefined,
        display: vm.display !== undefined,
      })),
    } satisfies MachineToolVmListResult;
  });

  const power = Effect.fn("MachineService.power")(function* (
    selector: string,
    input: {
      readonly actor: MachineActor;
      readonly action: MachinePowerAction;
      readonly confirm?: MachineConfirm | undefined;
    },
  ) {
    const machine = yield* configured(selector, input.actor, "power");
    const words = input.action === "shutdown" ? "shut down" : "restart";
    if (input.actor.kind === "agent") {
      if (input.confirm === undefined) {
        return yield* new MachineError({
          kind: "declined",
          machineId: machine.id,
          reason: `Only the user can ${words} ${machine.label} from here; ask them to do it in DevBench.`,
        });
      }
      yield* input.confirm({
        state: `machine-${input.action}:${machine.id}`,
        question: `An agent wants to ${words} ${machine.label} and the VMs running on it.`,
      });
    }
    yield* record(input.actor, machine, `machine-${input.action}`);
    const result = yield* ssh(
      {
        invocation: machineSsh(machine),
        command: "sh -s",
        stdin: powerScript(machine, input.action),
        timeoutMs: POWER_TIMEOUT_MS,
        maxOutputBytes: 16 * 1024,
      },
      machine,
    );
    const leaving = new TextDecoder().decode(result.stdout).includes(POWER_MARKER);
    // Going down may cut the SSH connection before systemctl's answer arrives.
    if (result.exitCode === 0 || (leaving && (result.exitCode === 255 || result.exitCode === null)))
      return;
    if (result.exitCode === 255 && isOfflineSshFailure(result.stderr)) {
      return yield* unreachable(machine, result.stderr);
    }
    if (!leaving) {
      return yield* failed(
        machine,
        `${machine.label} stays on because its VMs did not shut down in time. ${sshFailureLine(result.stderr)} Force them off or try again.`,
      );
    }
    return yield* failed(
      machine,
      `${machine.label} did not ${words}: ${sshFailureLine(result.stderr)} Its SSH user needs sudo without a password for systemctl poweroff and systemctl reboot.`,
    );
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

  const virshScreenshot = Effect.fn("MachineService.virshScreenshot")(function* (
    machine: MachineConfig,
    vm: MachineVmConfig,
  ) {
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
    return {
      machineId: machine.id,
      vmId: vm.id,
      ...image,
      source: "libvirt",
    } satisfies MachineScreenshot;
  });

  /** Where a screen's VNC display is, asking libvirt on the machine when the settings leave it open. */
  const displayTarget = Effect.fn("MachineService.displayTarget")(function* (screen: Screen) {
    const { machine, vm } = screen;
    const display = screenDisplay(screen);
    if (display === undefined) {
      return yield* new VncDisplay.VncDisplayError({
        reason: `${screen.label} has no VNC display in Settings > Machines.`,
      });
    }
    const password = yield* requireSettingsSecret(secrets, display.password).pipe(
      Effect.mapError(
        (error) => new VncDisplay.VncDisplayError({ reason: `VNC password: ${error.message}` }),
      ),
    );
    const invocation = machineSsh(machine);
    if (vm === undefined || !("mode" in display)) {
      return {
        invocation,
        host: display.host ?? "127.0.0.1",
        port: display.port ?? DEFAULT_GUEST_VNC_PORT,
        password,
      } satisfies VncDisplay.DisplayTarget;
    }
    if (display.mode === "guest") {
      const port = display.port ?? DEFAULT_GUEST_VNC_PORT;
      if (display.host !== undefined) {
        return {
          invocation,
          host: display.host,
          port,
          password,
        } satisfies VncDisplay.DisplayTarget;
      }
      // Through the guest's own SSH, so its VNC server can listen on its loopback only.
      const guest = yield* guestInvocation(machine, vm).pipe(
        Effect.mapError((error) => new VncDisplay.VncDisplayError({ reason: error.reason })),
      );
      if (guest === null) {
        return yield* new VncDisplay.VncDisplayError({
          reason: `${vm.label}'s display is a VNC server in the guest. Set up guest access or a VNC host for it in Settings > Machines.`,
        });
      }
      return {
        invocation: guest,
        host: "127.0.0.1",
        port,
        password,
      } satisfies VncDisplay.DisplayTarget;
    }
    if (display.port !== undefined) {
      return {
        invocation,
        host: display.host ?? "127.0.0.1",
        port: display.port,
        password,
      } satisfies VncDisplay.DisplayTarget;
    }
    const result = yield* transport
      .ssh({
        invocation,
        command: vncDisplayCommand(machine, vm),
        timeoutMs: 20_000,
        maxOutputBytes: 16 * 1024,
      })
      .pipe(
        Effect.mapError(
          () =>
            new VncDisplay.VncDisplayError({
              reason: "Could not start ssh. Install the OpenSSH client where DevBench runs.",
            }),
        ),
      );
    const found =
      result.exitCode === 0 ? parseVncDisplay(new TextDecoder().decode(result.stdout)) : null;
    if (found === null) {
      return yield* new VncDisplay.VncDisplayError({
        reason:
          result.exitCode === 0
            ? `libvirt reports no VNC display for ${vm.label}. Is it running, with a VNC graphics device?`
            : `virsh domdisplay ${vm.domain} failed: ${sshFailureLine(result.stderr)}`,
      });
    }
    return {
      invocation,
      host: display.host ?? found.host,
      port: found.port,
      password,
    } satisfies VncDisplay.DisplayTarget;
  });

  const fromDisplay = (machine: MachineConfig) =>
    Effect.mapError(
      (error: VncDisplay.VncDisplayError) =>
        new MachineError({ kind: "failed", machineId: machine.id, reason: error.reason }),
    );

  const vncCapture = Effect.fn("MachineService.vncCapture")(function* (
    screen: Screen,
    settleMs: number,
  ) {
    const shot = yield* displays.capture(screen.key, displayTarget(screen), {
      maxEdge: MAX_SCREENSHOT_EDGE,
      settleMs,
    });
    return {
      ...screenIds(screen),
      png: shot.png,
      width: shot.width,
      height: shot.height,
      screen: shot.screen,
      source: "vnc",
    } satisfies MachineScreenshot;
  });

  const remember = (screen: Screen, shot: MachineScreenshot) =>
    Effect.sync(() => {
      captures.set(screen.key, {
        image: { width: shot.width, height: shot.height },
        screen: shot.screen,
      });
    });

  const takeCapture = Effect.fn("MachineService.takeCapture")(function* (screen: Screen) {
    const { machine, vm } = screen;
    const overVnc = vncCapture(screen, CAPTURE_SETTLE_MS);
    const shot =
      vm === undefined
        ? yield* overVnc.pipe(fromDisplay(machine))
        : vm.display === undefined
          ? yield* virshScreenshot(machine, vm)
          : yield* overVnc.pipe(
              // VNC is the faster way; libvirt still shows the screen when the display fails.
              Effect.catch((error) =>
                Effect.logWarning("VNC capture failed; using virsh screenshot.", {
                  machineId: machine.id,
                  vmId: vm.id,
                  reason: error.reason,
                }).pipe(
                  Effect.andThen(virshScreenshot(machine, vm)),
                  // A VM without a QEMU screen has only the VNC error worth telling.
                  Effect.mapError(() => failed(machine, error.reason)),
                ),
              ),
            );
    yield* remember(screen, shot);
    return shot;
  });

  const selectScreen = Effect.fn("MachineService.selectScreen")(function* (
    machine: MachineConfig,
    vm: string | undefined,
  ) {
    return screenOf(machine, vm === undefined ? undefined : yield* fromResult(findVm(machine, vm)));
  });

  const withDisplay = (screen: Screen) =>
    screenDisplay(screen) === undefined
      ? Effect.fail(
          new MachineError({
            kind: "not-configured",
            machineId: screen.machine.id,
            reason: `${screen.label} has no VNC display, so its screen cannot be driven. The user sets one up in Settings > Machines.`,
          }),
        )
      : Effect.void;

  const capture = Effect.fn("MachineService.capture")(function* (
    selector: string,
    vmSelector: string | undefined,
    actor: MachineActor,
  ) {
    const machine = yield* configured(selector, actor, "see");
    const screen = yield* selectScreen(machine, vmSelector);
    if (screen.vm === undefined) yield* withDisplay(screen);
    const shot = yield* takeCapture(screen);
    yield* record(actor, machine, "screenshot", { vmId: shot.vmId, source: shot.source });
    return shot;
  });

  const sendInput = Effect.fn("MachineService.input")(function* (
    selector: string,
    vmSelector: string | undefined,
    input: {
      readonly actor: MachineActor;
      readonly actions: ReadonlyArray<MachineInputAction>;
      readonly capture: boolean;
    },
  ) {
    const machine = yield* configured(selector, input.actor, "control");
    const selected = yield* selectScreen(machine, vmSelector);
    yield* withDisplay(selected);
    const key = selected.key;
    if (input.actor.kind === "agent") {
      const now = yield* Clock.currentTimeMillis;
      if (!control.agentMayAct(key, now)) {
        return yield* new MachineError({
          kind: "declined",
          machineId: machine.id,
          reason: `The user has taken control of ${selected.label}'s screen. Wait until they hand it back, or ask them.`,
        });
      }
      control.agentActed(key, input.actor.threadId, now);
    }
    const target = displayTarget(selected);
    const screen = yield* displays.screenSize(key, target).pipe(fromDisplay(machine));
    const steps = planActions(
      input.actions,
      scaleFor(captures.get(key), screen, MAX_SCREENSHOT_EDGE),
    );
    if (typeof steps === "string") {
      return yield* new MachineError({
        kind: "invalid-request",
        machineId: machine.id,
        reason: steps,
      });
    }
    yield* record(input.actor, machine, "screen-input", {
      vmId: selected.vm?.id,
      actions: input.actions.length,
    });
    yield* displays.send(key, target, steps).pipe(fromDisplay(machine));
    if (input.actor.kind === "agent") {
      control.agentActed(key, input.actor.threadId, yield* Clock.currentTimeMillis);
    }
    const result = { ...screenIds(selected), actions: input.actions.length };
    if (!input.capture || checkAgentAccess(machine, "see", input.actor) !== undefined) {
      return result satisfies MachineInputResult;
    }
    const shot = yield* vncCapture(selected, ACTED_SETTLE_MS).pipe(fromDisplay(machine));
    yield* remember(selected, shot);
    return { ...result, screenshot: shot } satisfies MachineInputResult;
  });

  const userDisplay = Effect.fn("MachineService.userDisplay")(function* (
    machineId: string,
    vmId: string | undefined,
  ) {
    const screen = yield* selectScreen(yield* configured(machineId, userActor, undefined), vmId);
    yield* withDisplay(screen);
    return screen;
  });

  const displayFrame = Effect.fn("MachineService.displayFrame")(function* (input: {
    readonly machineId: string;
    readonly vmId?: string | undefined;
    readonly viewerId: string;
    readonly after?: number | undefined;
    readonly maxEdge?: number | undefined;
  }) {
    const screen = yield* userDisplay(input.machineId, input.vmId);
    const { machine, key } = screen;
    control.renew(key, input.viewerId, yield* Clock.currentTimeMillis);
    const frame = yield* displays
      .frame(key, displayTarget(screen), {
        after: input.after ?? -1,
        waitMs: input.after === undefined ? 0 : FRAME_WAIT_MS,
        maxEdge: input.maxEdge ?? DEFAULT_FRAME_EDGE,
      })
      .pipe(fromDisplay(machine));
    return {
      seq: frame.seq,
      image:
        frame.capture === null
          ? null
          : {
              mimeType: "image/png",
              data: Buffer.from(frame.capture.png).toString("base64"),
              width: frame.capture.width,
              height: frame.capture.height,
            },
      screen: frame.screen,
      controller: control.controller(key, yield* Clock.currentTimeMillis),
    } satisfies MachineDisplayFrame;
  });

  const displayInput = Effect.fn("MachineService.displayInput")(function* (input: {
    readonly machineId: string;
    readonly vmId?: string | undefined;
    readonly viewerId: string;
    readonly events: ReadonlyArray<MachineDisplayInputEvent>;
  }) {
    const screen = yield* userDisplay(input.machineId, input.vmId);
    const { machine, key } = screen;
    if (!control.renew(key, input.viewerId, yield* Clock.currentTimeMillis)) {
      return yield* new MachineError({
        kind: "declined",
        machineId: machine.id,
        reason: `Take control of ${screen.label}'s screen first.`,
      });
    }
    const steps = input.events.flatMap((event): ReadonlyArray<InputStep> => {
      if (event.type === "pointer") return [event];
      const keysym = keyKeysym(event.key);
      return keysym === null ? [] : [{ type: "key", keysym, down: event.down }];
    });
    yield* displays.send(key, displayTarget(screen), steps).pipe(fromDisplay(machine));
  });

  const displayControl = Effect.fn("MachineService.displayControl")(function* (input: {
    readonly machineId: string;
    readonly vmId?: string | undefined;
    readonly viewerId: string;
    readonly take: boolean;
  }) {
    const screen = yield* userDisplay(input.machineId, input.vmId);
    const { machine, key } = screen;
    const now = yield* Clock.currentTimeMillis;
    if (input.take) control.take(key, input.viewerId, now);
    else control.release(key, input.viewerId);
    yield* record(userActor, machine, input.take ? "display-take" : "display-release", {
      vmId: screen.vm?.id,
    });
    return control.controller(key, now);
  });

  return MachineService.of({
    list,
    status,
    testConnection,
    wake,
    exec,
    vmList,
    power,
    vmAction,
    capture,
    input: sendInput,
    displayFrame,
    displayInput,
    displayControl,
  });
});

export const layer = Layer.effect(MachineService, make);
