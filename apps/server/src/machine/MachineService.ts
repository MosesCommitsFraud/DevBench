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
  guestSsh,
  isOfflineSshFailure,
  machineSsh,
  parseStatusOutput,
  parseVncDisplay,
  screenshotCommand,
  sshFailureLine,
  statusScript,
  vmActionCommand,
  vmStatuses,
  vncDisplayCommand,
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
  readonly vmId: string;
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
  readonly vmId: string;
  readonly actions: number;
  /** Unset when not asked for, or when the agent may not see the machine. */
  readonly screenshot?: MachineScreenshot;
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
  control: "use the mouse and keyboard on the VMs of",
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
    readonly vmAction: (
      machine: string,
      vm: string,
      input: {
        readonly actor: MachineActor;
        readonly action: MachineVmAction;
        readonly confirm?: MachineConfirm | undefined;
      },
    ) => Effect.Effect<MachineStatus, MachineError>;
    /** Over VNC when the VM has a display set up, else with `virsh screenshot`. */
    readonly vmCapture: (
      machine: string,
      vm: string,
      actor: MachineActor,
    ) => Effect.Effect<MachineScreenshot, MachineError>;
    /**
     * Mouse and keyboard on the VM's VNC display. Coordinates are pixels of the last capture of
     * this VM, scaled back to the screen.
     */
    readonly vmInput: (
      machine: string,
      vm: string,
      input: {
        readonly actor: MachineActor;
        readonly actions: ReadonlyArray<MachineInputAction>;
        readonly capture: boolean;
      },
    ) => Effect.Effect<MachineInputResult, MachineError>;
    /** The user's live view; agents watch through `vmCapture`. */
    readonly displayFrame: (input: {
      readonly machineId: string;
      readonly vmId: string;
      readonly viewerId: string;
      readonly after?: number | undefined;
      readonly maxEdge?: number | undefined;
    }) => Effect.Effect<MachineDisplayFrame, MachineError>;
    /** Raw input from the viewer holding control, in screen pixels. */
    readonly displayInput: (input: {
      readonly machineId: string;
      readonly vmId: string;
      readonly viewerId: string;
      readonly events: ReadonlyArray<MachineDisplayInputEvent>;
    }) => Effect.Effect<void, MachineError>;
    readonly displayControl: (input: {
      readonly machineId: string;
      readonly vmId: string;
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

/** The host part of the guest's SSH address, which may be written `user@host`. */
const guestHost = (vm: MachineVmConfig) => vm.guest?.address?.split("@").at(-1);

const displayKey = (machine: MachineConfig, vm: MachineVmConfig) => `${machine.id}/${vm.id}`;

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
        display: vm.display !== undefined,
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

  /** Where the VM's VNC display is, asking libvirt on the machine when the settings leave it open. */
  const displayTarget = Effect.fn("MachineService.displayTarget")(function* (
    machine: MachineConfig,
    vm: MachineVmConfig,
  ) {
    const display = vm.display;
    if (display === undefined) {
      return yield* new VncDisplay.VncDisplayError({
        reason: `${vm.label} has no VNC display in Settings > Machines.`,
      });
    }
    const password = yield* requireSettingsSecret(secrets, display.password).pipe(
      Effect.mapError(
        (error) => new VncDisplay.VncDisplayError({ reason: `VNC password: ${error.message}` }),
      ),
    );
    const invocation = machineSsh(machine);
    if (display.mode === "guest") {
      const host = display.host ?? guestHost(vm);
      if (host === undefined) {
        return yield* new VncDisplay.VncDisplayError({
          reason: `${vm.label}'s display is a VNC server in the guest, but neither the display nor the guest has an address in Settings > Machines.`,
        });
      }
      return {
        invocation,
        host,
        port: display.port ?? DEFAULT_GUEST_VNC_PORT,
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
    machine: MachineConfig,
    vm: MachineVmConfig,
    settleMs: number,
  ) {
    const shot = yield* displays.capture(displayKey(machine, vm), displayTarget(machine, vm), {
      maxEdge: MAX_SCREENSHOT_EDGE,
      settleMs,
    });
    return {
      machineId: machine.id,
      vmId: vm.id,
      png: shot.png,
      width: shot.width,
      height: shot.height,
      screen: shot.screen,
      source: "vnc",
    } satisfies MachineScreenshot;
  });

  const remember = (machine: MachineConfig, vm: MachineVmConfig, shot: MachineScreenshot) =>
    Effect.sync(() => {
      captures.set(displayKey(machine, vm), {
        image: { width: shot.width, height: shot.height },
        screen: shot.screen,
      });
    });

  const capture = Effect.fn("MachineService.capture")(function* (
    machine: MachineConfig,
    vm: MachineVmConfig,
  ) {
    const shot =
      vm.display === undefined
        ? yield* virshScreenshot(machine, vm)
        : yield* vncCapture(machine, vm, CAPTURE_SETTLE_MS).pipe(
            // VNC is the faster way; libvirt still shows the screen when the display fails.
            Effect.catch((error) =>
              Effect.logWarning("VNC capture failed; using virsh screenshot.", {
                machineId: machine.id,
                vmId: vm.id,
                reason: error.reason,
              }).pipe(Effect.andThen(virshScreenshot(machine, vm))),
            ),
          );
    yield* remember(machine, vm, shot);
    return shot;
  });

  const vmCapture = Effect.fn("MachineService.vmCapture")(function* (
    selector: string,
    vmSelector: string,
    actor: MachineActor,
  ) {
    const machine = yield* configured(selector, actor, "see");
    const vm = yield* fromResult(findVm(machine, vmSelector));
    const shot = yield* capture(machine, vm);
    yield* record(actor, machine, "vm-screenshot", { vmId: vm.id, source: shot.source });
    return shot;
  });

  const withDisplay = (machine: MachineConfig, vm: MachineVmConfig) =>
    vm.display === undefined
      ? Effect.fail(
          new MachineError({
            kind: "not-configured",
            machineId: machine.id,
            reason: `${vm.label} has no VNC display, so its mouse and keyboard cannot be driven. The user sets one up in Settings > Machines.`,
          }),
        )
      : Effect.void;

  const vmInput = Effect.fn("MachineService.vmInput")(function* (
    selector: string,
    vmSelector: string,
    input: {
      readonly actor: MachineActor;
      readonly actions: ReadonlyArray<MachineInputAction>;
      readonly capture: boolean;
    },
  ) {
    const machine = yield* configured(selector, input.actor, "control");
    const vm = yield* fromResult(findVm(machine, vmSelector));
    yield* withDisplay(machine, vm);
    const key = displayKey(machine, vm);
    if (input.actor.kind === "agent") {
      const now = yield* Clock.currentTimeMillis;
      if (!control.agentMayAct(key, now)) {
        return yield* new MachineError({
          kind: "declined",
          machineId: machine.id,
          reason: `The user has taken control of ${vm.label}'s screen. Wait until they hand it back, or ask them.`,
        });
      }
      control.agentActed(key, input.actor.threadId, now);
    }
    const target = displayTarget(machine, vm);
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
    yield* record(input.actor, machine, "vm-input", {
      vmId: vm.id,
      actions: input.actions.length,
    });
    yield* displays.send(key, target, steps).pipe(fromDisplay(machine));
    if (input.actor.kind === "agent") {
      control.agentActed(key, input.actor.threadId, yield* Clock.currentTimeMillis);
    }
    const result = { machineId: machine.id, vmId: vm.id, actions: input.actions.length };
    if (!input.capture || checkAgentAccess(machine, "see", input.actor) !== undefined) {
      return result satisfies MachineInputResult;
    }
    const shot = yield* vncCapture(machine, vm, ACTED_SETTLE_MS).pipe(fromDisplay(machine));
    yield* remember(machine, vm, shot);
    return { ...result, screenshot: shot } satisfies MachineInputResult;
  });

  const userDisplay = Effect.fn("MachineService.userDisplay")(function* (
    machineId: string,
    vmId: string,
  ) {
    const machine = yield* configured(machineId, userActor, undefined);
    const vm = yield* fromResult(findVm(machine, vmId));
    yield* withDisplay(machine, vm);
    return { machine, vm, key: displayKey(machine, vm) };
  });

  const displayFrame = Effect.fn("MachineService.displayFrame")(function* (input: {
    readonly machineId: string;
    readonly vmId: string;
    readonly viewerId: string;
    readonly after?: number | undefined;
    readonly maxEdge?: number | undefined;
  }) {
    const { machine, vm, key } = yield* userDisplay(input.machineId, input.vmId);
    control.renew(key, input.viewerId, yield* Clock.currentTimeMillis);
    const frame = yield* displays
      .frame(key, displayTarget(machine, vm), {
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
    readonly vmId: string;
    readonly viewerId: string;
    readonly events: ReadonlyArray<MachineDisplayInputEvent>;
  }) {
    const { machine, vm, key } = yield* userDisplay(input.machineId, input.vmId);
    if (!control.renew(key, input.viewerId, yield* Clock.currentTimeMillis)) {
      return yield* new MachineError({
        kind: "declined",
        machineId: machine.id,
        reason: `Take control of ${vm.label}'s screen first.`,
      });
    }
    const steps = input.events.flatMap((event): ReadonlyArray<InputStep> => {
      if (event.type === "pointer") return [event];
      const keysym = keyKeysym(event.key);
      return keysym === null ? [] : [{ type: "key", keysym, down: event.down }];
    });
    yield* displays.send(key, displayTarget(machine, vm), steps).pipe(fromDisplay(machine));
  });

  const displayControl = Effect.fn("MachineService.displayControl")(function* (input: {
    readonly machineId: string;
    readonly vmId: string;
    readonly viewerId: string;
    readonly take: boolean;
  }) {
    const { machine, vm, key } = yield* userDisplay(input.machineId, input.vmId);
    const now = yield* Clock.currentTimeMillis;
    if (input.take) control.take(key, input.viewerId, now);
    else control.release(key, input.viewerId);
    yield* record(userActor, machine, input.take ? "display-take" : "display-release", {
      vmId: vm.id,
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
    vmAction,
    vmCapture,
    vmInput,
    displayFrame,
    displayInput,
    displayControl,
  });
});

export const layer = Layer.effect(MachineService, make);
