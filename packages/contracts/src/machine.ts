import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import { TrimmedNonEmptyString } from "./baseSchemas.ts";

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
  /** The guest's address as the machine sees it. */
  address: Schema.optional(SshDestination),
  sshUser: Schema.optional(SshUser),
  sshPort: Schema.optional(Port),
  identityFile: Schema.optional(IdentityFile),
});
export type MachineVmGuestConfig = typeof MachineVmGuestConfig.Type;

export const MachineVmConfig = Schema.Struct({
  id: MachineVmId,
  label: TrimmedNonEmptyString,
  /** The libvirt domain name. */
  domain: TrimmedNonEmptyString.check(Schema.isPattern(/^[^\s-][^\s]*$/)),
  guest: Schema.optional(MachineVmGuestConfig),
});
export type MachineVmConfig = typeof MachineVmConfig.Type;

const off = Schema.Boolean.pipe(Schema.withDecodingDefaultKey(Effect.succeed(false)));

/**
 * What agents may do on a machine and its VMs. `see`: list, status and screenshots.
 * `exec`: run commands. `power`: wake the machine and start or stop its VMs.
 */
export const MachineAgentAccess = Schema.Struct({ see: off, exec: off, power: off });
export type MachineAgentAccess = typeof MachineAgentAccess.Type;
export type MachineAgentPermission = keyof MachineAgentAccess;

const NO_MACHINE_AGENT_ACCESS: MachineAgentAccess = {
  see: false,
  exec: false,
  power: false,
};

export const machineAllowsAgents = (machine: { readonly agentAccess: MachineAgentAccess }) =>
  machine.agentAccess.see || machine.agentAccess.exec || machine.agentAccess.power;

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
  vms: Schema.Array(MachineVmConfig)
    .check(uniqueIds("VM"))
    .pipe(Schema.withDecodingDefaultKey(Effect.succeed([]))),
  agentAccess: MachineAgentAccess.pipe(
    Schema.withDecodingDefaultKey(Effect.succeed(NO_MACHINE_AGENT_ACCESS)),
  ),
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

export const MachineVmStatus = Schema.Struct({
  domain: Schema.String,
  /** Unset for a libvirt domain no VM in settings names. */
  vmId: Schema.optional(MachineVmId),
  label: Schema.optional(Schema.String),
  state: MachineVmState,
});
export type MachineVmStatus = typeof MachineVmStatus.Type;

export const MachineHostStats = Schema.Struct({
  hostname: Schema.String,
  os: Schema.String,
  uptimeSecs: Schema.Number,
  load: Schema.optional(Schema.Tuple([Schema.Number, Schema.Number, Schema.Number])),
  memoryTotalBytes: Schema.optional(Schema.Number),
  memoryAvailableBytes: Schema.optional(Schema.Number),
  diskTotalBytes: Schema.optional(Schema.Number),
  diskFreeBytes: Schema.optional(Schema.Number),
});
export type MachineHostStats = typeof MachineHostStats.Type;

/**
 * `offline`: SSH could not reach the machine (asleep, off or unplugged). `error`: it answered,
 * but the login or the status script failed.
 */
export const MachineReachability = Schema.Literals(["online", "offline", "error"]);
export type MachineReachability = typeof MachineReachability.Type;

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
});
export type MachineStatus = typeof MachineStatus.Type;

export const MachineListEntry = Schema.Struct({
  id: MachineId,
  label: Schema.String,
  wakeOnLan: Schema.Boolean,
  agentAccess: MachineAgentAccess,
  vms: Schema.Array(
    Schema.Struct({
      id: MachineVmId,
      label: Schema.String,
      domain: Schema.String,
      guestOs: Schema.optional(MachineGuestOs),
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

// RPC inputs. The UI acts on saved machines by id; testing a connection takes an unsaved one.

export const MachineIdInput = Schema.Struct({ machineId: MachineId });
export type MachineIdInput = typeof MachineIdInput.Type;

export const MachineWakeInput = Schema.Struct({
  machineId: MachineId,
  /** Wait this long for SSH to answer; 0 sends the packet and returns. */
  waitSecs: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 600 }))),
});
export type MachineWakeInput = typeof MachineWakeInput.Type;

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

export const MachineToolExecInput = Schema.Struct({
  machineId: machineSelector,
  command: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(32_000)).annotate({
    description:
      'Run by the login shell over SSH, without a TTY. Windows guests use cmd.exe; wrap PowerShell as `powershell -NoProfile -Command "..."`.',
  }),
  vmId: Schema.optional(
    vmSelector.annotate({ description: "Run inside this VM's guest instead." }),
  ),
  timeoutSecs: Schema.optional(
    Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 600 })).annotate({
      description: "Default 60.",
    }),
  ),
});

export const MachineToolVmActionInput = Schema.Struct({
  machineId: machineSelector,
  vmId: vmSelector,
  action: MachineVmAction.annotate({
    description: "shutdown asks the guest; destroy cuts power. All but start need the user's OK.",
  }),
});

export const MachineToolVmInput = Schema.Struct({ machineId: machineSelector, vmId: vmSelector });

export const MachineToolScreenshotResult = Schema.Struct({
  machineId: MachineId,
  vmId: MachineVmId,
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
      /** The guest has an SSH address, so `machine_exec` can run inside it. */
      exec: Schema.Boolean,
    }),
  ),
});
export type MachineToolVmListResult = typeof MachineToolVmListResult.Type;
