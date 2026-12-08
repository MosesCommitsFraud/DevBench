import {
  DEFAULT_LIBVIRT_URI,
  type MachineConfig,
  type MachineGpuStats,
  type MachineHostStats,
  type MachinePowerAction,
  type MachineResources,
  type MachineVmAction,
  type MachineVmConfig,
  type MachineVmState,
  type MachineVmStatus,
} from "@devbench/contracts";
import { shellSingleQuote } from "@devbench/ssh/command";

import { localModelScript } from "./localModels.ts";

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
  /** What libvirt reports, for a guest without an address in settings. */
  reportedAddress?: string | undefined,
): SshInvocation | null {
  const guest = vm.guest;
  const address = guest?.address ?? reportedAddress;
  if (guest === undefined || address === undefined) return null;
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
    destination: guest.sshUser === undefined ? address : `${guest.sshUser}@${address}`,
  };
}

const virsh = (machine: MachineConfig) =>
  `virsh -c ${shellSingleQuote(machine.libvirtUri ?? DEFAULT_LIBVIRT_URI)}`;

const NVIDIA_FIELDS = "name,utilization.gpu,memory.used,memory.total,temperature.gpu";

/** How long the status script watches the CPUs to tell how busy they are. */
const CPU_SAMPLE_SECS = "0.7";

const CPU_TIMES = `awk '/^cpu /{t=0; for(n=2;n<=9;n++) t+=$n; print t, $5+$6; exit}' /proc/stat 2>/dev/null`;

/** Where a VNC server listens: display :0 to :99. */
const VNC_PORTS = { first: 5900, last: 5999 } as const;

/**
 * Prints the ports VNC servers listen on, told by the greeting they send. A port in `known` is not
 * asked again: a VNC server counts a greeting without a login as a failed login, and TigerVNC
 * blocks every connection after a few of them.
 */
const vncScript = (known: ReadonlyArray<number>): ReadonlyArray<string> => [
  `for p in $(ss -Hltn 2>/dev/null | awk '{n=split($4,a,":"); p=a[n]; if (p>=${VNC_PORTS.first} && p<=${VNC_PORTS.last}) print p}' | sort -nu); do`,
  `  case " ${known.join(" ")} " in *" $p "*) echo "vnc|$p"; continue;; esac`,
  '  g=$(timeout 2 bash -c "exec 3<>/dev/tcp/127.0.0.1/$p && head -c 4 <&3" 2>/dev/null); [ "$g" = "RFB " ] && echo "vnc|$p"',
  "done",
];

/** Prints memory, disk, GPUs and CPU use; `between` runs while the CPUs are watched. */
const resourceScript = (between: ReadonlyArray<string> = []): ReadonlyArray<string> => [
  `[ -r /proc/meminfo ] && awk '/^MemTotal:/{t=$2} /^MemAvailable:/{a=$2} END{printf "mem|%.0f|%.0f\\n", t*1024, a*1024}' /proc/meminfo`,
  `df -Pk / 2>/dev/null | awk 'NR==2{printf "disk|%.0f|%.0f\\n", $2*1024, $4*1024}'`,
  // nvidia-smi prints its errors on stdout (e.g. when the only card is passed through to a VM), so
  // its output only counts when it succeeds.
  `command -v nvidia-smi >/dev/null 2>&1 && g=$(nvidia-smi --query-gpu=${NVIDIA_FIELDS} --format=csv,noheader,nounits 2>/dev/null) && printf '%s\\n' "$g" | sed 's/^/nvidia|/'`,
  "for d in /sys/class/drm/card[0-9]*/device; do",
  '  [ -r "$d/gpu_busy_percent" ] && echo "amdgpu|$(cat "$d/gpu_busy_percent")|$(cat "$d/mem_info_vram_used" 2>/dev/null)|$(cat "$d/mem_info_vram_total" 2>/dev/null)"',
  "done",
  `cpu0=$(${CPU_TIMES})`,
  ...between,
  `sleep ${CPU_SAMPLE_SECS}`,
  `cpu1=$(${CPU_TIMES})`,
  `echo "cpu|$(getconf _NPROCESSORS_ONLN 2>/dev/null)|$(echo "$cpu0 $cpu1" | awk 'NF==4 && $3>$1 {printf "%.1f", 100*(1-($4-$2)/($3-$1))}')"`,
];

/**
 * One round trip for the status: each line is `key|value...`, so a missing tool or an
 * unreadable file leaves its line out instead of failing the whole check.
 */
export function statusScript(machine: MachineConfig, knownVncPorts: ReadonlyArray<number>): string {
  const domainStats = (sample: 0 | 1) =>
    `[ "$vms" = ok ] && { echo "domtime|${sample}|$(date +%s%N)"; ${virsh(machine)} domstats --cpu-total --vcpu --balloon 2>/dev/null | sed -n "s/^ *//; /^Domain:/p; /^cpu.time=/p; /^vcpu.current=/p; /^balloon.\\(current\\|unused\\|usable\\)=/p" | sed 's/^/dom|${sample}|/'; }`;
  return [
    "export LC_ALL=C",
    'echo "host|$(hostname 2>/dev/null)"',
    // A missing file given to `.` ends a POSIX shell, so it is checked first.
    '[ -r /etc/os-release ] && . /etc/os-release; echo "os|${PRETTY_NAME:-$(uname -s)}"',
    '[ -r /proc/uptime ] && echo "up|$(cut -d. -f1 /proc/uptime)"',
    '[ -r /proc/loadavg ] && echo "load|$(cut -d" " -f1-3 /proc/loadavg | tr " " "|")"',
    "vms=no",
    "if command -v virsh >/dev/null 2>&1; then",
    `  if out=$(${virsh(machine)} list --all 2>&1); then`,
    '    vms=ok; echo "virsh|ok"',
    `    printf '%s\\n' "$out" | awk 'NR>2 && NF>=3 {name=$2; $1=""; $2=""; sub(/^ +/, ""); print "vm|" name "|" $0}'`,
    `    ${virsh(machine)} list --name 2>/dev/null | while IFS= read -r d; do`,
    '      [ -n "$d" ] || continue',
    `      a=$(${addressCommand(machine, '"$d"')}); [ -n "$a" ] && echo "addr|$d|$a"`,
    `      v=$(${virsh(machine)} domdisplay --type vnc "$d" 2>/dev/null | head -n 1); [ -n "$v" ] && echo "vmvnc|$d|$v"`,
    "    done",
    '  else echo "virsh|error|$(printf %s "$out" | head -n 1)"; fi',
    'else echo "virsh|missing"; fi',
    ...vncScript(knownVncPorts),
    ...resourceScript([domainStats(0)]),
    domainStats(1),
    ...localModelScript(machine),
    "exit 0",
    "",
  ].join("\n");
}

/** The guest's own figures, run inside a Linux guest. */
export const linuxGuestScript = (knownVncPorts: ReadonlyArray<number>) =>
  ["export LC_ALL=C", ...vncScript(knownVncPorts), ...resourceScript(), "exit 0", ""].join("\n");

const WINDOWS_GUEST_POWERSHELL = [
  "$ProgressPreference='SilentlyContinue'",
  "$o=Get-CimInstance Win32_OperatingSystem",
  "'mem|{0}|{1}' -f ([int64]$o.TotalVisibleMemorySize*1024),([int64]$o.FreePhysicalMemory*1024)",
  "$d=Get-CimInstance Win32_LogicalDisk -Filter \"DeviceID='$($env:SystemDrive)'\"",
  "'disk|{0}|{1}' -f $d.Size,$d.FreeSpace",
  "$c=@(Get-CimInstance Win32_Processor)",
  "'cpu|{0}|{1}' -f $env:NUMBER_OF_PROCESSORS,[int]($c|Measure-Object LoadPercentage -Average).Average",
  `[Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners()|?{$_.Port -ge ${VNC_PORTS.first} -and $_.Port -le ${VNC_PORTS.last}}|%{"vnc|$($_.Port)"}`,
  `if(Get-Command nvidia-smi -ErrorAction SilentlyContinue){nvidia-smi --query-gpu=${NVIDIA_FIELDS} --format=csv,noheader,nounits|%{"nvidia|$_"}}`,
].join("\n");

/** Encoded, so it runs the same whether the guest's SSH shell is cmd.exe or PowerShell. */
const encodedPowershell = (script: string) =>
  `powershell -NoProfile -NonInteractive -OutputFormat Text -EncodedCommand ${Buffer.from(
    `$ProgressPreference='SilentlyContinue'\n${script}`,
    "utf16le",
  ).toString("base64")}`;

export const windowsGuestCommand = encodedPowershell(WINDOWS_GUEST_POWERSHELL);

const EXIT_MARKER = "devbench-exit:";

/**
 * Runs the script sent on stdin, so neither its length nor its quotes meet a shell. An outer
 * PowerShell turns every failing exit code into 1, so the real one goes out on stderr.
 */
export const windowsScriptCommand = encodedPowershell(
  [
    "[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)",
    "$OutputEncoding=[Console]::OutputEncoding",
    // Python ignores the console's encoding when its output is piped.
    "$env:PYTHONIOENCODING='utf-8'",
    "$devbenchScript=[IO.StreamReader]::new([Console]::OpenStandardInput(),[Text.UTF8Encoding]::new($false)).ReadToEnd()",
    "$global:LASTEXITCODE=0",
    "try{. ([scriptblock]::Create($devbenchScript))}catch{[Console]::Error.WriteLine(($_|Out-String));$global:LASTEXITCODE=1}",
    `[Console]::Error.WriteLine("${EXIT_MARKER}$LASTEXITCODE")`,
    "exit $LASTEXITCODE",
  ].join("\n"),
);

/** Takes the exit code `windowsScriptCommand` sent out of stderr. */
export function windowsScriptExit(stderr: string): {
  readonly stderr: string;
  readonly exitCode?: number;
} {
  const match = new RegExp(`(?:^|\\n)${EXIT_MARKER}(-?\\d+)\\s*$`).exec(stderr);
  return match === null
    ? { stderr }
    : { stderr: stderr.slice(0, match.index), exitCode: Number(match[1]) };
}

const powershellQuote = (text: string) => `'${text.replaceAll("'", "''")}'`;

const inFolderPosix = (cwd: string) => `cd -- ${posixPath(cwd)} || exit 1\n`;
const inFolderWindows = (cwd: string) =>
  `Set-Location -LiteralPath ${powershellQuote(cwd)} -ErrorAction Stop\n`;

// A quoted ~ would not be the home folder.
const posixPath = (path: string) =>
  path === "~"
    ? '"$HOME"'
    : path.startsWith("~/")
      ? `"$HOME"/${shellSingleQuote(path.slice(2))}`
      : shellSingleQuote(path);

const windowsPath = (path: string) =>
  `$ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath(${powershellQuote(path)})`;

/** A command and what goes to its stdin. */
export interface RemoteRun {
  readonly command: string;
  readonly stdin?: string;
}

export function execRun(command: string, windows: boolean, cwd: string | undefined): RemoteRun {
  if (windows) {
    return {
      command: windowsScriptCommand,
      stdin: `${cwd === undefined ? "" : inFolderWindows(cwd)}${command}`,
    };
  }
  return { command: `${cwd === undefined ? "" : inFolderPosix(cwd)}${command}` };
}

/** Prints the file; a Windows guest prints it as base64, since its shells re-encode output. */
export const readFileCommand = (path: string, windows: boolean) =>
  windows
    ? encodedPowershell(
        `$ErrorActionPreference='Stop'\n[Convert]::ToBase64String([IO.File]::ReadAllBytes(${windowsPath(path)}))`,
      )
    : `cat -- ${posixPath(path)}`;

/** Writes stdin to the file, making its folder. */
export const writeFileCommand = (path: string, windows: boolean) =>
  windows
    ? encodedPowershell(
        [
          "$ErrorActionPreference='Stop'",
          `$p=${windowsPath(path)}`,
          "[void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($p))",
          "$f=[IO.File]::Create($p)",
          "try{[Console]::OpenStandardInput().CopyTo($f)}finally{$f.Close()}",
        ].join("\n"),
      )
    : `p=${posixPath(path)}; mkdir -p -- "$(dirname -- "$p")" && cat > "$p"`;

/** The first IPv4 address libvirt knows for a running domain: its DHCP lease, else its ARP entry. */
function addressCommand(machine: MachineConfig, quotedDomain: string): string {
  const from = (source: string) =>
    `${virsh(machine)} domifaddr --source ${source} ${quotedDomain} 2>/dev/null`;
  return `{ ${from("lease")}; ${from("arp")}; } | awk '$3=="ipv4"{split($4,a,"/"); print a[1]; exit}'`;
}

export const guestAddressCommand = (machine: MachineConfig, vm: MachineVmConfig) =>
  addressCommand(machine, shellSingleQuote(vm.domain));

/** An address libvirt reported, or undefined: it goes into an ssh command line. */
export function parseGuestAddress(output: string): string | undefined {
  const text = output.trim();
  return /^\d{1,3}(?:\.\d{1,3}){3}$/.test(text) ? text : undefined;
}

/** Printed once every VM is down and the machine is about to go. */
export const POWER_MARKER = "devbench-power-now";
/** How long the VMs get to shut down before the machine stays on. */
const VM_SHUTDOWN_WAIT_SECS = 120;

/**
 * Shuts the running VMs down, waits for them, then powers the machine. It stays on when a VM
 * does not go down, since cutting it off could damage the guest's disk.
 */
export function powerScript(machine: MachineConfig, action: MachinePowerAction): string {
  const verb = action === "shutdown" ? "poweroff" : "reboot";
  return [
    "export LC_ALL=C",
    `running() { ${virsh(machine)} list --name 2>/dev/null | sed '/^$/d'; }`,
    "if command -v virsh >/dev/null 2>&1; then",
    `  running | while IFS= read -r d; do ${virsh(machine)} shutdown "$d" >/dev/null 2>&1; done`,
    "  i=0",
    `  while [ -n "$(running)" ] && [ $i -lt ${VM_SHUTDOWN_WAIT_SECS} ]; do sleep 1; i=$((i + 1)); done`,
    "  left=$(running)",
    '  [ -z "$left" ] || { echo "Still running: $(echo "$left" | tr "\\n" " ")" >&2; exit 7; }',
    "fi",
    `echo ${POWER_MARKER}`,
    `sudo -n systemctl ${verb} 2>/dev/null || systemctl --no-ask-password ${verb}`,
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

export interface ParsedDomain {
  readonly domain: string;
  readonly state: MachineVmState;
  readonly address?: string;
  readonly screen?: { readonly mode: "libvirt" };
  readonly resources?: MachineResources;
}

export interface ParsedStatus {
  readonly host: MachineHostStats;
  readonly libvirt: { readonly available: boolean; readonly reason?: string };
  readonly domains: ReadonlyArray<ParsedDomain>;
}

const number = (text: string | undefined) => {
  const value = Number(text?.trim());
  return text !== undefined && text.trim() !== "" && Number.isFinite(value) ? value : undefined;
};

const MIB = 1024 * 1024;

/** Only the entries that have a value. */
const known = <T extends object>(values: T) =>
  Object.fromEntries(Object.entries(values).filter(([, value]) => value !== undefined)) as {
    readonly [K in keyof T]?: Exclude<T[K], undefined>;
  };

/** Reads the `cpu`, `mem`, `disk` and GPU lines of the status and guest scripts. */
export function parseResources(output: string): MachineResources {
  const resources: MachineResources = {};
  const gpus: Array<MachineGpuStats> = [];
  for (const line of output.split(/\r?\n/)) {
    const [key, ...fields] = line.split("|");
    const [first, second, third] = fields.map(number);
    if (key === "cpu") {
      Object.assign(resources, known({ cpuCount: first, cpuPercent: second }));
    } else if (key === "mem") {
      Object.assign(resources, known({ memoryTotalBytes: first, memoryAvailableBytes: second }));
    } else if (key === "disk") {
      Object.assign(resources, known({ diskTotalBytes: first, diskFreeBytes: second }));
    } else if (key === "amdgpu") {
      gpus.push({
        name: "AMD GPU",
        ...known({ percent: first, memoryUsedBytes: second, memoryTotalBytes: third }),
      });
    } else if (key === "nvidia") {
      const [name, ...values] = fields.join("|").split(",");
      // Not a CSV row of the query: an error message nvidia-smi printed instead.
      if (values.length < 3) continue;
      const [percent, used, total, temperatureC] = values.map(number);
      gpus.push({
        name: name?.trim() || "NVIDIA GPU",
        ...known({
          percent,
          memoryUsedBytes: used === undefined ? undefined : used * MIB,
          memoryTotalBytes: total === undefined ? undefined : total * MIB,
          temperatureC: temperatureC === undefined ? undefined : Math.round(temperatureC),
        }),
      });
    }
  }
  return gpus.length === 0 ? resources : { ...resources, gpus };
}

/** CPU and memory per domain from the two `domstats` samples. */
function parseDomainStats(lines: ReadonlyArray<string>): ReadonlyMap<string, MachineResources> {
  const times: Array<number | undefined> = [];
  const samples: Array<Map<string, Record<string, number>>> = [new Map(), new Map()];
  const current: Array<Record<string, number> | undefined> = [];
  for (const line of lines) {
    const [key, sampleText, ...rest] = line.split("|");
    const sample = sampleText === "0" ? 0 : sampleText === "1" ? 1 : undefined;
    if (sample === undefined) continue;
    const text = rest.join("|");
    if (key === "domtime") {
      times[sample] = number(text);
      continue;
    }
    if (key !== "dom") continue;
    const name = /^Domain: '(.*)'$/.exec(text)?.[1];
    if (name !== undefined) {
      current[sample] = {};
      samples[sample]!.set(name, current[sample]);
      continue;
    }
    const [field, value] = text.split("=");
    const parsed = number(value);
    if (field !== undefined && parsed !== undefined && current[sample]) {
      current[sample][field] = parsed;
    }
  }
  const elapsed = (times[1] ?? 0) - (times[0] ?? 0);
  return new Map(
    [...samples[1]!].map(([name, stats]) => {
      const before = samples[0]!.get(name)?.["cpu.time"];
      const after = stats["cpu.time"];
      const cpuCount = stats["vcpu.current"];
      const total = stats["balloon.current"];
      const free = stats["balloon.usable"] ?? stats["balloon.unused"];
      return [
        name,
        known({
          cpuCount,
          cpuPercent:
            before === undefined || after === undefined || !cpuCount || elapsed <= 0
              ? undefined
              : Math.min(100, Math.max(0, ((after - before) / elapsed / cpuCount) * 100)),
          memoryTotalBytes: total === undefined ? undefined : total * 1024,
          memoryAvailableBytes: free === undefined ? undefined : free * 1024,
        }) as MachineResources,
      ];
    }),
  );
}

/** The ports of the `vnc` lines, lowest first. */
export function parseVncPorts(output: string): ReadonlyArray<number> {
  return output
    .split(/\r?\n/)
    .flatMap((line) => {
      const port = number(/^vnc\|(\d+)$/.exec(line.trim())?.[1]);
      return port === undefined ? [] : [port];
    })
    .toSorted((left, right) => left - right);
}

export function parseStatusOutput(output: string): ParsedStatus {
  let hostname = "";
  let os = "";
  let uptimeSecs = 0;
  let load: readonly [number, number, number] | undefined;
  let libvirt: ParsedStatus["libvirt"] = {
    available: false,
    reason: "virsh did not answer.",
  };
  const found: Array<{ domain: string; state: MachineVmState }> = [];
  const addresses = new Map<string, string>();
  const vmScreens = new Map<string, number>();
  const lines = output.split(/\r?\n/);
  for (const line of lines) {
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
      case "virsh":
        libvirt =
          fields[0] === "ok"
            ? { available: true }
            : fields[0] === "missing"
              ? { available: false, reason: "virsh is not installed." }
              : { available: false, reason: fields.slice(1).join("|").trim() || "virsh failed." };
        break;
      case "vm":
        if (fields[0]) found.push({ domain: fields[0], state: vmState(fields.slice(1).join("|")) });
        break;
      case "vmvnc": {
        const display = parseVncDisplay(fields.at(-1) ?? "");
        if (display !== null) vmScreens.set(fields.slice(0, -1).join("|"), display.port);
        break;
      }
      case "addr": {
        const address = parseGuestAddress(fields.at(-1) ?? "");
        if (address !== undefined) addresses.set(fields.slice(0, -1).join("|"), address);
        break;
      }
    }
  }
  const stats = parseDomainStats(lines);
  const vmPorts = new Set(vmScreens.values());
  const screenPort = parseVncPorts(output).find((port) => !vmPorts.has(port));
  return {
    host: {
      hostname,
      os,
      uptimeSecs,
      ...(load === undefined ? {} : { load }),
      ...(screenPort === undefined ? {} : { screenPort }),
      ...parseResources(output),
    },
    libvirt,
    domains: found.map((entry) => {
      const resources = entry.state === "running" ? stats.get(entry.domain) : undefined;
      const address = addresses.get(entry.domain);
      return {
        ...entry,
        ...(address === undefined ? {} : { address }),
        ...(vmScreens.has(entry.domain) ? { screen: { mode: "libvirt" as const } } : {}),
        ...(resources === undefined || Object.keys(resources).length === 0 ? {} : { resources }),
      };
    }),
  };
}

/** Configured VMs first, in settings order, then any other domain libvirt reports. */
export function vmStatuses(
  machine: MachineConfig,
  domains: ParsedStatus["domains"],
  libvirtAvailable: boolean,
): ReadonlyArray<MachineVmStatus> {
  const byDomain = new Map(domains.map((entry) => [entry.domain, entry]));
  const configured = machine.vms.map((vm): MachineVmStatus => ({
    domain: vm.domain,
    state: "unknown",
    ...(libvirtAvailable ? byDomain.get(vm.domain) : undefined),
    vmId: vm.id,
    label: vm.label,
  }));
  const configuredDomains = new Set(machine.vms.map((vm) => vm.domain));
  return [...configured, ...domains.filter((entry) => !configuredDomains.has(entry.domain))];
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
