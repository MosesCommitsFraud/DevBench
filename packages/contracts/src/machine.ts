import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import { TrimmedNonEmptyString } from "./baseSchemas.ts";
import { SettingsSecretValue } from "./settingsSecretValue.ts";

/**
 * Machines are computers DevBench reaches over SSH to wake, inspect and drive for the user and
 * its agents: typically a home server that sleeps until Wake-on-LAN and runs libvirt VMs.
 */

export const DEFAULT_LIBVIRT_URI = "qemu:///system";
export const DEFAULT_WAKE_ON_LAN_BROADCAST = "255.255.255.255";
export const DEFAULT_WAKE_ON_LAN_PORT = 9;

const ConfigId = TrimmedNonEmptyString.check(
  Schema.isMaxLength(64),
  Schema.isPattern(/^[a-zA-Z0-9][a-zA-Z0-9_-]*$/),
);

export const MachineId = ConfigId;
export type MachineId = typeof MachineId.Type;

export const MachineVmId = ConfigId;
export type MachineVmId = typeof MachineVmId.Type;

const Port = Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 65535 }));

// These values reach ssh's ProxyCommand, which a shell runs: only characters that occur in host
// names, aliases, user@host and IPv6 brackets, and no leading "-" that ssh would read as an option.
const SshDestination = TrimmedNonEmptyString.check(
  Schema.isPattern(/^[A-Za-z0-9_.@:%[\]][A-Za-z0-9_.@:%[\]-]*$/),
);

const SshUser = TrimmedNonEmptyString.check(Schema.isPattern(/^[A-Za-z0-9_.][A-Za-z0-9_.-]*$/));

// A key path may contain spaces, but none of the characters a shell would act on.
const IdentityFile = TrimmedNonEmptyString.check(Schema.isPattern(/^[^"'`$;|&<>\r\n]+$/));

/**
 * The six bytes of a MAC address written as `00:00:5E:00:53:01`, `00-00-5E-00-53-01`,
 * `0000.5E00.5301` or `00005E005301`, or null when `text` is none of those.
 */
export function parseMacAddress(text: string): ReadonlyArray<number> | null {
  const trimmed = text.trim();
  if (!/^[0-9a-fA-F:.\- ]+$/.test(trimmed)) return null;
  const hex = trimmed.replace(/[^0-9a-fA-F]/g, "");
  if (hex.length !== 12) return null;
  const bytes: Array<number> = [];
  for (let index = 0; index < 12; index += 2) {
    bytes.push(Number.parseInt(hex.slice(index, index + 2), 16));
  }
  return bytes;
}

export const MacAddress = TrimmedNonEmptyString.check(
  Schema.makeFilter(
    (value: string) =>
      parseMacAddress(value) !== null || "Enter a MAC address such as 00:00:5E:00:53:01.",
  ),
);

function isIpv4Address(text: string): boolean {
  const parts = text.split(".");
  return parts.length === 4 && parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255);
}

const Ipv4Address = TrimmedNonEmptyString.check(
  Schema.makeFilter(
    (value: string) => isIpv4Address(value) || "Enter an IPv4 address such as 192.0.2.255.",
  ),
);

export const MachineSshConfig = Schema.Struct({
  /** An SSH config alias or `user@host`. */
  target: SshDestination,
  port: Schema.optional(Port),
  identityFile: Schema.optional(IdentityFile),
  /** Passed to `ssh -J`. */
  jumpHost: Schema.optional(SshDestination),
});
export type MachineSshConfig = typeof MachineSshConfig.Type;

export const MachineWakeOnLanConfig = Schema.Struct({
  mac: MacAddress,
  /** Where the magic packet goes; the network's broadcast address when the default is not routed. */
  broadcast: Schema.optional(Ipv4Address),
  port: Schema.optional(Port),
});
export type MachineWakeOnLanConfig = typeof MachineWakeOnLanConfig.Type;

export const MachineGuestOs = Schema.Literals(["windows", "linux"]);
export type MachineGuestOs = typeof MachineGuestOs.Type;

/** How DevBench reaches a VM's own SSH server, through its machine as the jump host. */
export const MachineVmGuestConfig = Schema.Struct({
  os: MachineGuestOs,
  /** The guest's address as the machine sees it; unset asks libvirt for it. */
  address: Schema.optional(SshDestination),
  sshUser: Schema.optional(SshUser),
  sshPort: Schema.optional(Port),
  identityFile: Schema.optional(IdentityFile),
});
export type MachineVmGuestConfig = typeof MachineVmGuestConfig.Type;

/**
 * `libvirt`: QEMU's own VNC display, found with `virsh domdisplay` unless a port is given.
 * `guest`: a VNC server inside the guest, at the guest's address unless a host is given.
 */
export const MachineVmDisplayMode = Schema.Literals(["libvirt", "guest"]);
export type MachineVmDisplayMode = typeof MachineVmDisplayMode.Type;

export const DEFAULT_GUEST_VNC_PORT = 5900;

// The host and port reach `ssh -W host:port`: a DNS name, an IPv4 address or a bracketed IPv6
// address, never a leading "-" or anything ssh would split.
const DisplayHost = TrimmedNonEmptyString.check(
  Schema.isMaxLength(253),
  Schema.makeFilter(
    (value: string) =>
      /^[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)*$/.test(
        value,
      ) ||
      /^\[[0-9A-Fa-f:.]+\]$/.test(value) ||
      "Enter a host name or an IP address such as 192.0.2.20.",
  ),
);

/** Where DevBench finds a VM's screen to watch and drive over VNC, through the machine. */
export const MachineVmDisplayConfig = Schema.Struct({
  mode: MachineVmDisplayMode,
  /**
   * As the machine sees it. libvirt: defaults to what libvirt reports; guest: the guest's own
   * loopback, reached through its SSH server.
   */
  host: Schema.optional(DisplayHost),
  /** libvirt: defaults to what libvirt reports; guest: 5900. */
  port: Schema.optional(Port),
  /**
   * The VNC password, kept in the secret store, or the secret provider to read it from. VNC uses
   * its first 8 characters. This is `secretSetting` from settings.ts, which imports this module.
   */
  password: SettingsSecretValue.pipe(
    Schema.withDecodingDefaultKey(Effect.succeed("")),
    Schema.annotateKey({ settingsSecret: true }),
  ),
});
export type MachineVmDisplayConfig = typeof MachineVmDisplayConfig.Type;

/** The machine's own desktop, from a VNC server running on it; unset finds one without a password. */
export const MachineDisplayConfig = Schema.Struct({
  /** Defaults to the machine's loopback. */
  host: Schema.optional(DisplayHost),
  /** Unset finds the VNC server listening on the machine. */
  port: Schema.optional(Port),
  password: SettingsSecretValue.pipe(
    Schema.withDecodingDefaultKey(Effect.succeed("")),
    Schema.annotateKey({ settingsSecret: true }),
  ),
});
export type MachineDisplayConfig = typeof MachineDisplayConfig.Type;

export const MachineVmConfig = Schema.Struct({
  id: MachineVmId,
  label: TrimmedNonEmptyString,
  /** The libvirt domain name. */
  domain: TrimmedNonEmptyString.check(Schema.isPattern(/^[^\s-][^\s]*$/)),
  guest: Schema.optional(MachineVmGuestConfig),
  display: Schema.optional(MachineVmDisplayConfig),
});
export type MachineVmConfig = typeof MachineVmConfig.Type;

export const MachineLocalModelId = ConfigId;
export type MachineLocalModelId = typeof MachineLocalModelId.Type;

export const DEFAULT_LOCAL_MODEL_PORT = 8080;
export const DEFAULT_LOCAL_MODEL_HEALTH_PATH = "/v1/models";

const ShellCommand = TrimmedNonEmptyString.check(Schema.isMaxLength(4000));

/**
 * A model server DevBench starts and stops on the machine with plain shell commands, and finds
 * running by asking its OpenAI-compatible API on the machine's loopback.
 */
export const MachineLocalModelConfig = Schema.Struct({
  id: MachineLocalModelId,
  label: TrimmedNonEmptyString,
  /** Run by the machine's login shell; may block until the model answers, which can take long. */
  startCommand: ShellCommand,
  stopCommand: ShellCommand,
  /** Defaults to `DEFAULT_LOCAL_MODEL_PORT`. */
  port: Schema.optional(Port),
  /** Defaults to `DEFAULT_LOCAL_MODEL_HEALTH_PATH`. It goes into a curl command line. */
  healthPath: Schema.optional(
    TrimmedNonEmptyString.check(
      Schema.isMaxLength(200),
      Schema.isPattern(/^\/[A-Za-z0-9_.~/%?=&-]*$/),
    ),
  ),
});
export type MachineLocalModelConfig = typeof MachineLocalModelConfig.Type;

export const localModelPort = (model: MachineLocalModelConfig) =>
  model.port ?? DEFAULT_LOCAL_MODEL_PORT;

const off = Schema.Boolean.pipe(Schema.withDecodingDefaultKey(Effect.succeed(false)));

/**
 * What agents may do on a machine and its VMs. `see`: list, status and screenshots.
 * `exec`: run commands. `power`: wake, restart or shut down the machine and its VMs.
 * `control`: mouse and keyboard on its screen and its VMs' screens.
 */
export const MachineAgentAccess = Schema.Struct({
  see: off,
  exec: off,
  power: off,
  control: off,
});
export type MachineAgentAccess = typeof MachineAgentAccess.Type;
export type MachineAgentPermission = keyof MachineAgentAccess;

const NO_MACHINE_AGENT_ACCESS: MachineAgentAccess = {
  see: false,
  exec: false,
  power: false,
  control: false,
};

export const machineAllowsAgents = (machine: { readonly agentAccess: MachineAgentAccess }) =>
  machine.agentAccess.see ||
  machine.agentAccess.exec ||
  machine.agentAccess.power ||
  machine.agentAccess.control;

const uniqueIds = (what: string) =>
  Schema.makeFilter(
    (items: ReadonlyArray<{ readonly id: string }>) =>
      new Set(items.map((item) => item.id)).size === items.length || `${what} ids must be unique.`,
  );

export const MachineConfig = Schema.Struct({
  id: MachineId,
  label: TrimmedNonEmptyString,
  ssh: MachineSshConfig,
  wakeOnLan: Schema.optional(MachineWakeOnLanConfig),
  /** Defaults to `DEFAULT_LIBVIRT_URI`. */
  libvirtUri: Schema.optional(
    TrimmedNonEmptyString.check(Schema.isPattern(/^[a-z][a-z0-9+.-]*:\/\/[^\s'"]*$/)),
  ),
  display: Schema.optional(MachineDisplayConfig),
  vms: Schema.Array(MachineVmConfig)
    .check(uniqueIds("VM"))
    .pipe(Schema.withDecodingDefaultKey(Effect.succeed([]))),
  agentAccess: MachineAgentAccess.pipe(
    Schema.withDecodingDefaultKey(Effect.succeed(NO_MACHINE_AGENT_ACCESS)),
  ),
  /** Model servers that share the machine's GPU with the VMs passing it through. */
  localModels: Schema.optional(Schema.Array(MachineLocalModelConfig).check(uniqueIds("Model"))),
});
export type MachineConfig = typeof MachineConfig.Type;

export const MachineConfigs = Schema.Array(MachineConfig).check(uniqueIds("Machine"));

export const MachineVmState = Schema.Literals([
  "running",
  "paused",
  "shut-off",
  "in-shutdown",
  "crashed",
  "suspended",
  "unknown",
]);
export type MachineVmState = typeof MachineVmState.Type;

export const MachineGpuStats = Schema.Struct({
  name: Schema.String,
  /** 0 to 100. */
  percent: Schema.optional(Schema.Number),
  memoryUsedBytes: Schema.optional(Schema.Number),
  memoryTotalBytes: Schema.optional(Schema.Number),
  temperatureC: Schema.optional(Schema.Number),
});
export type MachineGpuStats = typeof MachineGpuStats.Type;

/** What a machine or a VM's guest uses. A value DevBench could not read is left out. */
export const MachineResources = Schema.Struct({
  cpuCount: Schema.optional(Schema.Number),
  /** 0 to 100 over all CPUs. */
  cpuPercent: Schema.optional(Schema.Number),
  memoryTotalBytes: Schema.optional(Schema.Number),
  memoryAvailableBytes: Schema.optional(Schema.Number),
  diskTotalBytes: Schema.optional(Schema.Number),
  diskFreeBytes: Schema.optional(Schema.Number),
  gpus: Schema.optional(Schema.Array(MachineGpuStats)),
});
export type MachineResources = typeof MachineResources.Type;

export const MachineVmStatus = Schema.Struct({
  domain: Schema.String,
  /** Unset for a libvirt domain no VM in settings names. */
  vmId: Schema.optional(MachineVmId),
  label: Schema.optional(Schema.String),
  state: MachineVmState,
  /** The guest's address, as libvirt reports it while it runs. */
  address: Schema.optional(Schema.String),
  /** A VNC screen found while it runs: QEMU's own, or a VNC server in the guest with its port. */
  screen: Schema.optional(
    Schema.Union([
      Schema.Struct({ mode: Schema.Literal("libvirt") }),
      Schema.Struct({ mode: Schema.Literal("guest"), port: Schema.Number }),
    ]),
  ),
  resources: Schema.optional(MachineResources),
  /** Whether a running guest answered over SSH; unset without guest access. */
  guestAnswered: Schema.optional(Schema.Boolean),
  /** It passes one of the machine's GPUs through, so it cannot run beside a local model. */
  usesGpu: Schema.optional(Schema.Boolean),
});
export type MachineVmStatus = typeof MachineVmStatus.Type;

export const MachineHostStats = Schema.Struct({
  hostname: Schema.String,
  os: Schema.String,
  uptimeSecs: Schema.Number,
  /** The port of a VNC server found on the machine that is not a VM's screen. */
  screenPort: Schema.optional(Schema.Number),
  load: Schema.optional(Schema.Tuple([Schema.Number, Schema.Number, Schema.Number])),
  ...MachineResources.fields,
});
export type MachineHostStats = typeof MachineHostStats.Type;

/**
 * `offline`: SSH could not reach the machine (asleep, off or unplugged). `error`: it answered,
 * but the login or the status script failed.
 */
export const MachineReachability = Schema.Literals(["online", "offline", "error"]);
export type MachineReachability = typeof MachineReachability.Type;

/** A GPU of the machine that a VM passes through. */
export const MachineSharedGpu = Schema.Struct({
  /** The PCI address, such as `0000:01:00.0`. */
  address: Schema.String,
  name: Schema.String,
  /** The kernel driver bound now: the host's (such as `nvidia`), or `vfio-pci` while a VM may take it. */
  driver: Schema.optional(Schema.String),
  /** The libvirt domain holding it now. */
  domain: Schema.optional(Schema.String),
});
export type MachineSharedGpu = typeof MachineSharedGpu.Type;

/** Whether a local model's API answered on the machine at the last check. */
export const MachineLocalModelStatus = Schema.Struct({
  id: MachineLocalModelId,
  ready: Schema.Boolean,
});
export type MachineLocalModelStatus = typeof MachineLocalModelStatus.Type;

export const MachineStatus = Schema.Struct({
  machineId: MachineId,
  /** Epoch milliseconds. */
  checkedAt: Schema.Number,
  reachability: MachineReachability,
  reason: Schema.optional(Schema.String),
  host: Schema.optional(MachineHostStats),
  libvirt: Schema.optional(
    Schema.Struct({ available: Schema.Boolean, reason: Schema.optional(Schema.String) }),
  ),
  vms: Schema.Array(MachineVmStatus),
  /** Only for a machine with local models. */
  sharedGpus: Schema.optional(Schema.Array(MachineSharedGpu)),
  localModels: Schema.optional(Schema.Array(MachineLocalModelStatus)),
});
export type MachineStatus = typeof MachineStatus.Type;

/** A power action that has not finished yet. */
export const MachineActivity = Schema.Literals(["starting", "stopping", "restarting"]);
export type MachineActivity = typeof MachineActivity.Type;

export const MachineListEntry = Schema.Struct({
  id: MachineId,
  label: Schema.String,
  wakeOnLan: Schema.Boolean,
  /** The machine has a desktop of its own to watch and drive, set up or found. */
  display: Schema.Boolean,
  agentAccess: MachineAgentAccess,
  vms: Schema.Array(
    Schema.Struct({
      id: MachineVmId,
      label: Schema.String,
      domain: Schema.String,
      guestOs: Schema.optional(MachineGuestOs),
      /** A VNC display is set up or was found, so its screen can be watched and driven. */
      display: Schema.Boolean,
      activity: Schema.optional(MachineActivity),
    }),
  ),
  activity: Schema.optional(MachineActivity),
  localModels: Schema.Array(
    Schema.Struct({
      id: MachineLocalModelId,
      label: Schema.String,
      port: Schema.Number,
      activity: Schema.optional(MachineActivity),
      /** Why the last start or stop failed, until the next one. */
      failure: Schema.optional(Schema.String),
    }),
  ),
  /** The last status DevBench read, or null before the first one. */
  status: Schema.NullOr(MachineStatus),
});
export type MachineListEntry = typeof MachineListEntry.Type;

export const MachineListResult = Schema.Struct({ machines: Schema.Array(MachineListEntry) });
export type MachineListResult = typeof MachineListResult.Type;

export const MachineVmAction = Schema.Literals(["start", "shutdown", "reboot", "destroy"]);
export type MachineVmAction = typeof MachineVmAction.Type;

export const MachinePowerAction = Schema.Literals(["shutdown", "reboot"]);
export type MachinePowerAction = typeof MachinePowerAction.Type;

export const MachineWakeResult = Schema.Struct({
  /** False when it was not asked to wait or it did not answer in time. */
  online: Schema.Boolean,
  waitedSecs: Schema.Number,
  status: Schema.NullOr(MachineStatus),
});
export type MachineWakeResult = typeof MachineWakeResult.Type;

export const MachineExecResult = Schema.Struct({
  /** Null when the command was stopped at its timeout. */
  exitCode: Schema.NullOr(Schema.Int),
  stdout: Schema.String,
  stderr: Schema.String,
  stdoutTruncated: Schema.Boolean,
  stderrTruncated: Schema.Boolean,
  timedOut: Schema.Boolean,
  durationMs: Schema.Number,
});
export type MachineExecResult = typeof MachineExecResult.Type;

export const MachineErrorKind = Schema.Literals([
  "not-found",
  "permission-denied",
  "unreachable",
  "invalid-request",
  "not-configured",
  "declined",
  "failed",
]);
export type MachineErrorKind = typeof MachineErrorKind.Type;

/** No cause: this reaches the browser and agents, and `reason` already says what went wrong. */
export class MachineError extends Schema.TaggedError<MachineError>()("MachineError", {
  kind: MachineErrorKind,
  machineId: Schema.optional(Schema.String),
  reason: Schema.String,
}) {
  override get message(): string {
    return this.reason;
  }
}
export const isMachineError = Schema.is(MachineError);

/** Where a thread's agent works: a machine, or one of its VMs. */
export const ThreadWorkOn = Schema.Struct({
  machineId: MachineId,
  vmId: Schema.optional(MachineVmId),
});
export type ThreadWorkOn = typeof ThreadWorkOn.Type;

// RPC inputs. The UI acts on saved machines by id; testing a connection takes an unsaved one.

export const MachineIdInput = Schema.Struct({ machineId: MachineId });
export type MachineIdInput = typeof MachineIdInput.Type;

export const MachinesSubscribeInput = Schema.Struct({
  /** The figures are on screen: check every few seconds instead of now and then. */
  live: Schema.optional(Schema.Boolean),
});
export type MachinesSubscribeInput = typeof MachinesSubscribeInput.Type;

export const MachineWakeInput = Schema.Struct({
  machineId: MachineId,
  /** Wait this long for SSH to answer; 0 sends the packet and returns. */
  waitSecs: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 600 }))),
});
export type MachineWakeInput = typeof MachineWakeInput.Type;

export const MachinePowerInput = Schema.Struct({
  machineId: MachineId,
  action: MachinePowerAction,
});
export type MachinePowerInput = typeof MachinePowerInput.Type;

export const MachineLocalModelAction = Schema.Literals(["start", "stop"]);
export type MachineLocalModelAction = typeof MachineLocalModelAction.Type;

export const MachineLocalModelActionInput = Schema.Struct({
  machineId: MachineId,
  modelId: MachineLocalModelId,
  action: MachineLocalModelAction,
});
export type MachineLocalModelActionInput = typeof MachineLocalModelActionInput.Type;

export const MachineVmActionInput = Schema.Struct({
  machineId: MachineId,
  vmId: MachineVmId,
  action: MachineVmAction,
});
export type MachineVmActionInput = typeof MachineVmActionInput.Type;

// MCP tool shapes. Ids may also be given as a label or, for VMs, the libvirt domain name.

const machineSelector = Schema.String.annotate({ description: "Machine id or name." });
const vmSelector = Schema.String.annotate({ description: "VM id, name or libvirt domain." });

export const MachineToolListInput = Schema.Struct({
  refresh: Schema.optional(
    Schema.Boolean.annotate({ description: "Check each machine now. Default: last known state." }),
  ),
});

export const MachineToolTargetInput = Schema.Struct({ machineId: machineSelector });

export const MachineToolWakeInput = Schema.Struct({
  machineId: machineSelector,
  waitSecs: Schema.optional(
    Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 600 })).annotate({
      description: "Seconds to wait for SSH to answer. Default 180; 0 returns at once.",
    }),
  ),
});

export const MachineToolPowerInput = Schema.Struct({
  machineId: machineSelector,
  action: MachinePowerAction.annotate({
    description: "Shuts its running VMs down first. Needs the user's OK.",
  }),
});

export const MachineToolExecInput = Schema.Struct({
  machineId: machineSelector,
  command: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(32_000)).annotate({
    description:
      "A script without a TTY: the login shell's on Linux, Windows PowerShell 5.1's in a Windows guest.",
  }),
  vmId: Schema.optional(
    vmSelector.annotate({ description: "Run inside this VM's guest instead." }),
  ),
  cwd: Schema.optional(
    Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1000)).annotate({
      description: "Folder there to run in. Default: home.",
    }),
  ),
  timeoutSecs: Schema.optional(
    Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 600 })).annotate({
      description: "Default 60.",
    }),
  ),
});

const remotePath = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(1000)).annotate({
  description: "Path there; relative to home.",
});
const guestSelector = Schema.optional(
  vmSelector.annotate({ description: "In this VM's guest instead." }),
);

export const MachineToolReadFileInput = Schema.Struct({
  machineId: machineSelector,
  vmId: guestSelector,
  path: remotePath,
  offset: Schema.optional(
    Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)).annotate({ description: "First line." }),
  ),
  limit: Schema.optional(
    Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)).annotate({ description: "Lines." }),
  ),
});

export const MachineReadFileResult = Schema.Struct({
  text: Schema.String,
  /** The first line in `text`, and how many lines the file has. */
  firstLine: Schema.Int,
  totalLines: Schema.Int,
  truncated: Schema.Boolean,
});
export type MachineReadFileResult = typeof MachineReadFileResult.Type;

export const MachineFileEdit = Schema.Struct({ oldText: Schema.String, newText: Schema.String });
export type MachineFileEdit = typeof MachineFileEdit.Type;

export const MachineToolWriteFileInput = Schema.Struct({
  machineId: machineSelector,
  vmId: guestSelector,
  path: remotePath,
  content: Schema.optional(
    Schema.String.check(Schema.isMaxLength(1_000_000)).annotate({
      description: "The whole file; folders are made.",
    }),
  ),
  edits: Schema.optional(
    Schema.Array(MachineFileEdit).check(Schema.isMinLength(1), Schema.isMaxLength(100)).annotate({
      description: "Instead of content: each oldText must occur exactly once.",
    }),
  ),
});

export const MachineWriteFileResult = Schema.Struct({ path: Schema.String, bytes: Schema.Int });
export type MachineWriteFileResult = typeof MachineWriteFileResult.Type;

export const MachineToolVmActionInput = Schema.Struct({
  machineId: machineSelector,
  vmId: vmSelector,
  action: MachineVmAction.annotate({
    description: "shutdown asks the guest; destroy cuts power. All but start need the user's OK.",
  }),
});

export const MachineToolLocalModelActionInput = Schema.Struct({
  machineId: machineSelector,
  modelId: Schema.String.annotate({ description: "Local model id or name." }),
  action: MachineLocalModelAction.annotate({
    description:
      "start stops another running model first and fails while a VM holds the GPU; it returns once the start command runs, so check local_model_list until the model is ready.",
  }),
});

/** Who has a machine's shared GPU now. */
export const MachineGpuOwner = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("host"), driver: Schema.optional(Schema.String) }),
  Schema.Struct({
    kind: Schema.Literal("vm"),
    domain: Schema.String,
    vmId: Schema.optional(MachineVmId),
  }),
  /** Bound to vfio-pci with no VM running on it, so neither a model nor the host can use it. */
  Schema.Struct({ kind: Schema.Literal("detached") }),
]);
export type MachineGpuOwner = typeof MachineGpuOwner.Type;

export const MachineLocalModelsResult = Schema.Struct({
  machineId: MachineId,
  reachability: MachineReachability,
  /** Unset when no VM passes a GPU through or the machine did not answer. */
  gpuOwner: Schema.optional(MachineGpuOwner),
  models: Schema.Array(
    Schema.Struct({
      id: MachineLocalModelId,
      label: Schema.String,
      state: Schema.Literals(["ready", "starting", "stopping", "stopped"]),
      /** The OpenAI-compatible API, as seen on the machine itself. */
      endpoint: Schema.String,
      failure: Schema.optional(Schema.String),
    }),
  ),
  /** VMs that need the GPU: starting one stops the running model. */
  gpuVms: Schema.Array(
    Schema.Struct({ id: MachineVmId, label: Schema.String, state: MachineVmState }),
  ),
});
export type MachineLocalModelsResult = typeof MachineLocalModelsResult.Type;

const screenSelector = Schema.optional(
  Schema.String.annotate({
    description: "VM id, name or libvirt domain. Omit for the machine's own desktop.",
  }),
);

export const MachineToolScreenInput = Schema.Struct({
  machineId: machineSelector,
  vmId: screenSelector,
});

export const MachineToolScreenshotResult = Schema.Struct({
  machineId: MachineId,
  vmId: Schema.optional(MachineVmId),
  screenshot: Schema.Struct({
    mimeType: Schema.Literal("image/png"),
    data: Schema.String,
    width: Schema.Int,
    height: Schema.Int,
  }),
});
export type MachineToolScreenshotResult = typeof MachineToolScreenshotResult.Type;

export const MachineToolVmListResult = Schema.Struct({
  machineId: MachineId,
  reachability: MachineReachability,
  vms: Schema.Array(
    Schema.Struct({
      id: MachineVmId,
      label: Schema.String,
      domain: Schema.String,
      state: MachineVmState,
      guestOs: Schema.optional(MachineGuestOs),
      /** The guest's SSH is set up, so `machine_exec` can run inside it. */
      exec: Schema.Boolean,
      /** A VNC display is set up, so `vm_act` can drive it. */
      display: Schema.Boolean,
    }),
  ),
});
export type MachineToolVmListResult = typeof MachineToolVmListResult.Type;

// Driving a VM's screen. Coordinates are pixels of the last screenshot `vm_screenshot` or
// `vm_act` returned; DevBench scales them to the screen.

const Coordinate = Schema.Finite.check(Schema.isGreaterThanOrEqualTo(0));
const ScreenPoint = Schema.Struct({ x: Coordinate, y: Coordinate });

export const MachineMouseButton = Schema.Literals(["left", "right", "middle"]);
export type MachineMouseButton = typeof MachineMouseButton.Type;

export const MachineInputAction = Schema.Union([
  Schema.Struct({ type: Schema.Literal("move"), x: Coordinate, y: Coordinate }),
  Schema.Struct({
    type: Schema.Literal("click"),
    x: Coordinate,
    y: Coordinate,
    button: Schema.optional(MachineMouseButton.annotate({ description: "Default left." })),
    double: Schema.optional(Schema.Boolean),
  }),
  Schema.Struct({
    type: Schema.Literal("drag"),
    from: ScreenPoint,
    to: ScreenPoint,
    button: Schema.optional(MachineMouseButton.annotate({ description: "Default left." })),
  }),
  Schema.Struct({
    type: Schema.Literal("scroll"),
    x: Coordinate,
    y: Coordinate,
    dx: Schema.optional(
      Schema.Int.check(Schema.isBetween({ minimum: -50, maximum: 50 })).annotate({
        description: "Wheel steps; positive scrolls right.",
      }),
    ),
    dy: Schema.optional(
      Schema.Int.check(Schema.isBetween({ minimum: -50, maximum: 50 })).annotate({
        description: "Wheel steps; positive scrolls down.",
      }),
    ),
  }),
  Schema.Struct({
    type: Schema.Literal("type"),
    text: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(4000)).annotate({
      description: "Typed key by key into the focused field; a newline presses Enter.",
    }),
  }),
  Schema.Struct({
    type: Schema.Literal("key"),
    keys: TrimmedNonEmptyString.check(Schema.isMaxLength(100)).annotate({
      description:
        "A key or a combo joined by +, such as enter, ctrl+c, alt+f4, win+r, ctrl+alt+delete.",
    }),
  }),
  Schema.Struct({
    type: Schema.Literal("wait"),
    ms: Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 10_000 })),
  }),
]);
export type MachineInputAction = typeof MachineInputAction.Type;

export const MachineToolActInput = Schema.Struct({
  machineId: machineSelector,
  vmId: screenSelector,
  actions: Schema.Array(MachineInputAction).check(Schema.isMinLength(1), Schema.isMaxLength(50)),
  screenshot: Schema.optional(
    Schema.Boolean.annotate({
      description: "Return a screenshot after acting. Default true; needs the see permission.",
    }),
  ),
});
export type MachineToolActInput = typeof MachineToolActInput.Type;

export const MachineToolActResult = Schema.Struct({
  machineId: MachineId,
  vmId: Schema.optional(MachineVmId),
  actions: Schema.Int,
  screenshot: Schema.optional(MachineToolScreenshotResult.fields.screenshot),
});
export type MachineToolActResult = typeof MachineToolActResult.Type;

// The app's desktop viewer. Each open viewer has its own id, so control is held by one of them.

export const MachineDisplayViewerId = TrimmedNonEmptyString.check(Schema.isMaxLength(64));

/** `user` names the viewer holding control; `agent` means an agent acted in the last seconds. */
export const MachineDisplayController = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("none") }),
  Schema.Struct({ kind: Schema.Literal("agent"), threadId: Schema.String }),
  Schema.Struct({ kind: Schema.Literal("user"), viewerId: Schema.String }),
]);
export type MachineDisplayController = typeof MachineDisplayController.Type;

export const MachineDisplayFrameInput = Schema.Struct({
  machineId: MachineId,
  /** Unset for the machine's own desktop. */
  vmId: Schema.optional(MachineVmId),
  viewerId: MachineDisplayViewerId,
  /** The last frame's `seq`: waits a little for a newer one and sends no pixels if none came. */
  after: Schema.optional(Schema.Int),
  maxEdge: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 160, maximum: 4096 }))),
});
export type MachineDisplayFrameInput = typeof MachineDisplayFrameInput.Type;

export const MachineDisplayFrame = Schema.Struct({
  seq: Schema.Int,
  /** Null when nothing changed since `after`. */
  image: Schema.NullOr(
    Schema.Struct({
      mimeType: Schema.Literal("image/png"),
      data: Schema.String,
      width: Schema.Int,
      height: Schema.Int,
    }),
  ),
  /** The VM's screen size; input coordinates are in these pixels. */
  screen: Schema.Struct({ width: Schema.Int, height: Schema.Int }),
  controller: MachineDisplayController,
});
export type MachineDisplayFrame = typeof MachineDisplayFrame.Type;

/** Raw input from the viewer, in screen pixels; `key` is a DOM `KeyboardEvent.key`. */
export const MachineDisplayInputEvent = Schema.Union([
  Schema.Struct({
    type: Schema.Literal("pointer"),
    x: Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 65535 })),
    y: Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 65535 })),
    /** Bit 0 left, 1 middle, 2 right, 3 and 4 wheel up and down, 5 and 6 wheel left and right. */
    buttons: Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 255 })),
  }),
  Schema.Struct({
    type: Schema.Literal("key"),
    key: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(32)),
    down: Schema.Boolean,
  }),
]);
export type MachineDisplayInputEvent = typeof MachineDisplayInputEvent.Type;

export const MachineDisplayInputInput = Schema.Struct({
  machineId: MachineId,
  /** Unset for the machine's own desktop. */
  vmId: Schema.optional(MachineVmId),
  viewerId: MachineDisplayViewerId,
  events: Schema.Array(MachineDisplayInputEvent).check(Schema.isMaxLength(500)),
});
export type MachineDisplayInputInput = typeof MachineDisplayInputInput.Type;

export const MachineDisplayControlInput = Schema.Struct({
  machineId: MachineId,
  /** Unset for the machine's own desktop. */
  vmId: Schema.optional(MachineVmId),
  viewerId: MachineDisplayViewerId,
  /** True takes control from an agent or another viewer; false hands it back. */
  take: Schema.Boolean,
});
export type MachineDisplayControlInput = typeof MachineDisplayControlInput.Type;

export const MachineDisplayControlResult = Schema.Struct({ controller: MachineDisplayController });
export type MachineDisplayControlResult = typeof MachineDisplayControlResult.Type;

// Who may use a shared GPU. A VM holds its passed-through devices from start until it is off.

const HOLDS_DEVICES: ReadonlySet<MachineVmState> = new Set([
  "running",
  "paused",
  "in-shutdown",
  "suspended",
]);

export const vmHoldsDevices = (state: MachineVmState) => HOLDS_DEVICES.has(state);

/** The VMs that pass a GPU through and hold it now. */
export const gpuVmsHolding = (status: MachineStatus | null | undefined) =>
  (status?.vms ?? []).filter((vm) => vm.usesGpu === true && vmHoldsDevices(vm.state));

/** Who has the shared GPU now, or undefined when no VM passes one through. */
export function gpuOwner(status: MachineStatus | null | undefined): MachineGpuOwner | undefined {
  const gpus = status?.sharedGpus ?? [];
  if (gpus.length === 0) return undefined;
  const held = gpus.find((gpu) => gpu.domain !== undefined)?.domain;
  if (held !== undefined) {
    const vmId = status?.vms.find((vm) => vm.domain === held)?.vmId;
    return { kind: "vm", domain: held, ...(vmId === undefined ? {} : { vmId }) };
  }
  if (gpus.some((gpu) => gpu.driver === "vfio-pci")) return { kind: "detached" };
  const driver = gpus.find((gpu) => gpu.driver !== undefined)?.driver;
  return { kind: "host", ...(driver === undefined ? {} : { driver }) };
}
