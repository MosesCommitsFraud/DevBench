import {
  DEFAULT_LIBVIRT_URI,
  type MachineConfig,
  type MachineHostStats,
  type MachineVmAction,
  type MachineVmConfig,
  type MachineVmState,
  type MachineVmStatus,
} from "@devbench/contracts";
import { shellSingleQuote } from "@devbench/ssh/command";

/** Everything after the destination is one remote command line, run by the login shell. */
export interface SshInvocation {
  readonly args: ReadonlyArray<string>;
  readonly destination: string;
}

const commonOptions = (connectTimeoutSecs: number) => [
  "-o",
  "BatchMode=yes",
  "-o",
  `ConnectTimeout=${connectTimeoutSecs}`,
  // DevBench always sends its own command, so an alias's RemoteCommand or RequestTTY must not apply.
  "-o",
  "RemoteCommand=none",
  "-o",
  "RequestTTY=no",
  "-o",
  "ServerAliveInterval=15",
  "-o",
  "ServerAliveCountMax=3",
];

const hostOptions = (ssh: MachineConfig["ssh"]) => [
  ...(ssh.port === undefined ? [] : ["-p", String(ssh.port)]),
  ...(ssh.identityFile === undefined ? [] : ["-i", ssh.identityFile]),
  ...(ssh.jumpHost === undefined ? [] : ["-J", ssh.jumpHost]),
];

export function machineSsh(machine: MachineConfig, connectTimeoutSecs = 10): SshInvocation {
  return {
    args: [...commonOptions(connectTimeoutSecs), ...hostOptions(machine.ssh)],
    destination: machine.ssh.target,
  };
}

// ssh runs a ProxyCommand through the user's shell on POSIX and splits it like a Windows
// command line on Windows; double quotes protect a path with spaces in both.
const proxyArg = (value: string) => (/^[\w@%+=:,./\\-]+$/.test(value) ? value : `"${value}"`);

/**
 * The guest's own SSH server, reached through the machine: `ssh -W` there forwards the
 * connection, so the guest needs no port open beyond the machine.
 */
export function guestSsh(
  sshCommand: string,
  machine: MachineConfig,
  vm: MachineVmConfig,
  connectTimeoutSecs = 10,
): SshInvocation | null {
  const guest = vm.guest;
  if (guest?.address === undefined) return null;
  const proxy = [
    sshCommand,
    "-o",
    "BatchMode=yes",
    "-o",
    `ConnectTimeout=${connectTimeoutSecs}`,
    ...hostOptions(machine.ssh),
    "-W",
    "%h:%p",
    machine.ssh.target,
  ]
    .map(proxyArg)
    .join(" ");
  return {
    args: [
      ...commonOptions(connectTimeoutSecs),
      "-o",
      `ProxyCommand=${proxy}`,
      ...(guest.sshPort === undefined ? [] : ["-p", String(guest.sshPort)]),
      ...(guest.identityFile === undefined ? [] : ["-i", guest.identityFile]),
    ],
    destination: guest.sshUser === undefined ? guest.address : `${guest.sshUser}@${guest.address}`,
  };
}

const virsh = (machine: MachineConfig) =>
  `virsh -c ${shellSingleQuote(machine.libvirtUri ?? DEFAULT_LIBVIRT_URI)}`;

/**
 * One round trip for the status: each line is `key|value...`, so a missing tool or an
 * unreadable file leaves its line out instead of failing the whole check.
 */
export function statusScript(machine: MachineConfig): string {
  return [
    "export LC_ALL=C",
    'echo "host|$(hostname 2>/dev/null)"',
    // A missing file given to `.` ends a POSIX shell, so it is checked first.
    '[ -r /etc/os-release ] && . /etc/os-release; echo "os|${PRETTY_NAME:-$(uname -s)}"',
    '[ -r /proc/uptime ] && echo "up|$(cut -d. -f1 /proc/uptime)"',
    '[ -r /proc/loadavg ] && echo "load|$(cut -d" " -f1-3 /proc/loadavg | tr " " "|")"',
    `[ -r /proc/meminfo ] && awk '/^MemTotal:/{t=$2} /^MemAvailable:/{a=$2} END{printf "mem|%.0f|%.0f\\n", t*1024, a*1024}' /proc/meminfo`,
    `df -Pk / 2>/dev/null | awk 'NR==2{printf "disk|%.0f|%.0f\\n", $2*1024, $4*1024}'`,
    "if command -v virsh >/dev/null 2>&1; then",
    `  if out=$(${virsh(machine)} list --all 2>&1); then`,
    '    echo "virsh|ok"',
    `    printf '%s\\n' "$out" | awk 'NR>2 && NF>=3 {name=$2; $1=""; $2=""; sub(/^ +/, ""); print "vm|" name "|" $0}'`,
    '  else echo "virsh|error|$(printf %s "$out" | head -n 1)"; fi',
    'else echo "virsh|missing"; fi',
    "exit 0",
    "",
  ].join("\n");
}

const VM_STATES: Readonly<Record<string, MachineVmState>> = {
  running: "running",
  idle: "running",
  blocked: "running",
  paused: "paused",
  "shut off": "shut-off",
  "in shutdown": "in-shutdown",
  dying: "in-shutdown",
  crashed: "crashed",
  pmsuspended: "suspended",
};

const vmState = (text: string): MachineVmState => VM_STATES[text.trim().toLowerCase()] ?? "unknown";

export interface ParsedStatus {
  readonly host: MachineHostStats;
  readonly libvirt: { readonly available: boolean; readonly reason?: string };
  readonly domains: ReadonlyArray<{ readonly domain: string; readonly state: MachineVmState }>;
}

const number = (text: string | undefined) => {
  const value = Number(text?.trim());
  return text !== undefined && text.trim() !== "" && Number.isFinite(value) ? value : undefined;
};

export function parseStatusOutput(output: string): ParsedStatus {
  let hostname = "";
  let os = "";
  let uptimeSecs = 0;
  let load: readonly [number, number, number] | undefined;
  let memory: { total?: number | undefined; available?: number | undefined } = {};
  let disk: { total?: number | undefined; free?: number | undefined } = {};
  let libvirt: ParsedStatus["libvirt"] = {
    available: false,
    reason: "virsh did not answer.",
  };
  const domains: Array<{ domain: string; state: MachineVmState }> = [];
  for (const line of output.split(/\r?\n/)) {
    const [key, ...fields] = line.split("|");
    switch (key) {
      case "host":
        hostname = fields.join("|").trim();
        break;
      case "os":
        os = fields.join("|").trim();
        break;
      case "up":
        uptimeSecs = number(fields[0]) ?? 0;
        break;
      case "load": {
        const [one, five, fifteen] = fields.map(number);
        if (one !== undefined && five !== undefined && fifteen !== undefined) {
          load = [one, five, fifteen];
        }
        break;
      }
      case "mem":
        memory = { total: number(fields[0]), available: number(fields[1]) };
        break;
      case "disk":
        disk = { total: number(fields[0]), free: number(fields[1]) };
        break;
      case "virsh":
        libvirt =
          fields[0] === "ok"
            ? { available: true }
            : fields[0] === "missing"
              ? { available: false, reason: "virsh is not installed." }
              : { available: false, reason: fields.slice(1).join("|").trim() || "virsh failed." };
        break;
      case "vm":
        if (fields[0])
          domains.push({ domain: fields[0], state: vmState(fields.slice(1).join("|")) });
        break;
    }
  }
  return {
    host: {
      hostname,
      os,
      uptimeSecs,
      ...(load === undefined ? {} : { load }),
      ...(memory.total === undefined ? {} : { memoryTotalBytes: memory.total }),
      ...(memory.available === undefined ? {} : { memoryAvailableBytes: memory.available }),
      ...(disk.total === undefined ? {} : { diskTotalBytes: disk.total }),
      ...(disk.free === undefined ? {} : { diskFreeBytes: disk.free }),
    },
    libvirt,
    domains,
  };
}

/** Configured VMs first, in settings order, then any other domain libvirt reports. */
export function vmStatuses(
  machine: MachineConfig,
  domains: ParsedStatus["domains"],
  libvirtAvailable: boolean,
): ReadonlyArray<MachineVmStatus> {
  const byDomain = new Map(domains.map((entry) => [entry.domain, entry.state]));
  const configured = machine.vms.map((vm): MachineVmStatus => ({
    domain: vm.domain,
    vmId: vm.id,
    label: vm.label,
    state: libvirtAvailable ? (byDomain.get(vm.domain) ?? "unknown") : "unknown",
  }));
  const known = new Set(machine.vms.map((vm) => vm.domain));
  return [
    ...configured,
    ...domains
      .filter((entry) => !known.has(entry.domain))
      .map((entry): MachineVmStatus => ({ domain: entry.domain, state: entry.state })),
  ];
}

export function vmActionCommand(
  machine: MachineConfig,
  vm: MachineVmConfig,
  action: MachineVmAction,
): string {
  return `${virsh(machine)} ${action} ${shellSingleQuote(vm.domain)}`;
}

/** Writes the frame to a temporary file on the machine, prints its bytes and removes it. */
export function screenshotCommand(machine: MachineConfig, vm: MachineVmConfig): string {
  return [
    "f=$(mktemp) || exit 1",
    `${virsh(machine)} screenshot ${shellSingleQuote(vm.domain)} --file "$f" >/dev/null || { rm -f "$f"; exit 3; }`,
    'cat "$f"; code=$?; rm -f "$f"; exit $code',
  ].join("\n");
}

/** QEMU's own VNC display for the domain, as `vnc://host:display`. */
export function vncDisplayCommand(machine: MachineConfig, vm: MachineVmConfig): string {
  return `${virsh(machine)} domdisplay --type vnc ${shellSingleQuote(vm.domain)}`;
}

/**
 * Host and port from `virsh domdisplay`'s `vnc://127.0.0.1:0` (a display number, port 5900 + n).
 * A display listening on every address is reached on the machine's loopback.
 */
export function parseVncDisplay(output: string): { host: string; port: number } | null {
  const line = output
    .split(/\r?\n/)
    .map((entry) => entry.trim())
    .find((entry) => entry.startsWith("vnc://"));
  const match = line === undefined ? null : /^vnc:\/\/(\[[^\]]+\]|[^:/]+):(\d+)/.exec(line);
  if (!match) return null;
  const listen = match[1]!;
  const host = ["0.0.0.0", "[::]", "localhost"].includes(listen) ? "127.0.0.1" : listen;
  return { host, port: 5900 + Number(match[2]) };
}

// ssh exits 255 for its own failures. These lines mean nothing answered at that address:
// the machine is asleep or off rather than misconfigured.
const OFFLINE_PATTERNS = [
  /Connection timed out/i,
  /Operation timed out/i,
  /No route to host/i,
  /Network is unreachable/i,
  /Connection refused/i,
  /Host is down/i,
  /Could not resolve hostname/i,
  /Name or service not known/i,
];

export function isOfflineSshFailure(stderr: string): boolean {
  return OFFLINE_PATTERNS.some((pattern) => pattern.test(stderr));
}

/** The line of ssh's stderr that says what went wrong, bounded for a status or an error. */
export function sshFailureLine(stderr: string): string {
  const lines = stderr
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0 && !line.startsWith("Warning: Permanently added"));
  const line =
    lines.find((candidate) => /^ssh:|Permission denied|Host key/i.test(candidate)) ?? lines.at(-1);
  return (line ?? "SSH failed.").slice(0, 300);
}
