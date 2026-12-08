import {
  DEFAULT_LIBVIRT_URI,
  DEFAULT_LOCAL_MODEL_HEALTH_PATH,
  type MachineConfig,
  type MachineLocalModelConfig,
  type MachineLocalModelStatus,
  type MachineSharedGpu,
  type MachineVmStatus,
  localModelPort,
  vmHoldsDevices,
} from "@devbench/contracts";
import { shellSingleQuote } from "@devbench/ssh/command";

/**
 * Local models share the machine's GPU with the VMs that pass it through: libvirt detaches the
 * card from the host driver when such a VM starts and gives it back when it stops. Either a model
 * runs on it, or such a VM does.
 */

export const localModelsOf = (machine: MachineConfig): ReadonlyArray<MachineLocalModelConfig> =>
  machine.localModels ?? [];

export const healthUrl = (model: MachineLocalModelConfig) =>
  `http://127.0.0.1:${localModelPort(model)}${model.healthPath ?? DEFAULT_LOCAL_MODEL_HEALTH_PATH}`;

/** The API as clients on the machine reach it. */
export const modelEndpoint = (model: MachineLocalModelConfig) =>
  `http://127.0.0.1:${localModelPort(model)}/v1`;

const HEALTH_TIMEOUT_SECS = 3;

/** One line per model: `model|<id>|ok` when its API answers, else `model|<id>|down`. */
export const healthCheckLines = (
  models: ReadonlyArray<MachineLocalModelConfig>,
): ReadonlyArray<string> =>
  models.map((model) => {
    const url = shellSingleQuote(healthUrl(model));
    return `if { command -v curl >/dev/null 2>&1 && curl -fsS -m ${HEALTH_TIMEOUT_SECS} -o /dev/null ${url}; } || { ! command -v curl >/dev/null 2>&1 && wget -q -T ${HEALTH_TIMEOUT_SECS} -O /dev/null ${url}; }; then echo "model|${model.id}|ok"; else echo "model|${model.id}|down"; fi 2>/dev/null`;
  });

/**
 * Lines for the status script of a machine with local models: its PCI devices with their drivers,
 * the PCI devices each libvirt domain passes through, and whether each model's API answers.
 */
export function localModelScript(machine: MachineConfig): ReadonlyArray<string> {
  const models = localModelsOf(machine);
  if (models.length === 0) return [];
  const virsh = `virsh -c ${shellSingleQuote(machine.libvirtUri ?? DEFAULT_LIBVIRT_URI)}`;
  return [
    `command -v lspci >/dev/null 2>&1 && lspci -Dnnk 2>/dev/null | sed 's/^/pci|/'`,
    `[ "$vms" = ok ] && ${virsh} list --all --name 2>/dev/null | while IFS= read -r d; do`,
    '  [ -n "$d" ] || continue',
    `  ${virsh} dumpxml "$d" 2>/dev/null | awk -v d="$d" '/<hostdev/,/<\\/hostdev>/ {print "hostdev|" d "|" $0}'`,
    "done",
    ...healthCheckLines(models),
  ];
}

export interface PciDevice {
  readonly address: string;
  readonly name: string;
  /** The PCI class, such as `0300`. */
  readonly classCode: string;
  readonly driver?: string;
}

/** The devices of `lspci -Dnnk`, given as the `pci|` lines of the status. */
export function parseLspci(output: string): ReadonlyArray<PciDevice> {
  const devices: Array<PciDevice> = [];
  for (const raw of output.split(/\r?\n/)) {
    if (!raw.startsWith("pci|")) continue;
    const line = raw.slice(4);
    const header =
      /^([0-9a-fA-F]{4}:[0-9a-fA-F]{2}:[0-9a-fA-F]{2}\.[0-7])\s+[^[]*\[([0-9a-fA-F]{4})\]:\s*(.*)$/.exec(
        line,
      );
    if (header) {
      const name = header[3]!
        .replace(/\s*\(rev [^)]*\)\s*$/, "")
        .replace(/\s*\[[0-9a-fA-F]{4}:[0-9a-fA-F]{4}\]\s*$/, "")
        .trim();
      devices.push({
        address: header[1]!.toLowerCase(),
        classCode: header[2]!.toLowerCase(),
        name,
      });
      continue;
    }
    const driver = /^\s+Kernel driver in use:\s*(\S+)/.exec(line)?.[1];
    const last = devices.at(-1);
    if (driver !== undefined && last !== undefined)
      devices[devices.length - 1] = { ...last, driver };
  }
  return devices;
}

/** Display controllers: VGA, 3D and other display classes. */
const isDisplay = (device: PciDevice) => device.classCode.startsWith("03");

const hex = (text: string | undefined, width: number) => {
  const value = text === undefined ? Number.NaN : Number.parseInt(text, 16);
  return Number.isFinite(value) ? value.toString(16).padStart(width, "0") : undefined;
};

/** The host PCI addresses each domain passes through, from the `hostdev|` lines of the status. */
export function parseHostdevs(output: string): ReadonlyMap<string, ReadonlySet<string>> {
  const xml = new Map<string, string>();
  for (const raw of output.split(/\r?\n/)) {
    if (!raw.startsWith("hostdev|")) continue;
    const rest = raw.slice("hostdev|".length);
    const split = rest.indexOf("|");
    if (split <= 0) continue;
    const domain = rest.slice(0, split);
    xml.set(domain, `${xml.get(domain) ?? ""}${rest.slice(split + 1)}\n`);
  }
  const result = new Map<string, ReadonlySet<string>>();
  for (const [domain, text] of xml) {
    const addresses = new Set<string>();
    for (const hostdev of text.matchAll(/<hostdev\b([^>]*)>([\s\S]*?)<\/hostdev>/g)) {
      if (!/type=['"]pci['"]/.test(hostdev[1]!)) continue;
      const source = /<source\b[^>]*>([\s\S]*?)<\/source>/.exec(hostdev[2]!)?.[1] ?? "";
      const address = /<address\b([^>]*)\/?>/.exec(source)?.[1];
      if (address === undefined) continue;
      const attribute = (name: string) =>
        new RegExp(`\\b${name}=['"](?:0x)?([0-9a-fA-F]+)['"]`).exec(address)?.[1];
      const parts = [
        hex(attribute("domain"), 4) ?? "0000",
        hex(attribute("bus"), 2),
        hex(attribute("slot"), 2),
        hex(attribute("function"), 1),
      ];
      if (parts.some((part) => part === undefined)) continue;
      addresses.add(`${parts[0]}:${parts[1]}:${parts[2]}.${parts[3]}`);
    }
    if (addresses.size > 0) result.set(domain, addresses);
  }
  return result;
}

export interface GpuSharing {
  readonly sharedGpus: ReadonlyArray<MachineSharedGpu>;
  /** The domains that pass one of them through. */
  readonly gpuDomains: ReadonlySet<string>;
}

/**
 * The host's display devices that a domain passes through, with the domain holding each now.
 * `vms` are the domains libvirt reported, with their state.
 */
export function gpuSharing(output: string, vms: ReadonlyArray<MachineVmStatus>): GpuSharing {
  const displays = parseLspci(output).filter(isDisplay);
  const hostdevs = parseHostdevs(output);
  const holding = new Set(vms.filter((vm) => vmHoldsDevices(vm.state)).map((vm) => vm.domain));
  const gpuDomains = new Set<string>();
  const sharedGpus: Array<MachineSharedGpu> = [];
  for (const device of displays) {
    const users = [...hostdevs].filter(([, addresses]) => addresses.has(device.address));
    if (users.length === 0) continue;
    for (const [domain] of users) gpuDomains.add(domain);
    const holder = users.find(([domain]) => holding.has(domain))?.[0];
    sharedGpus.push({
      address: device.address,
      name: device.name,
      ...(device.driver === undefined ? {} : { driver: device.driver }),
      ...(holder === undefined ? {} : { domain: holder }),
    });
  }
  return { sharedGpus, gpuDomains };
}

/** Which model's API answered, from the `model|` lines of the status. */
export function parseModelHealth(output: string): ReadonlyMap<string, boolean> {
  const health = new Map<string, boolean>();
  for (const line of output.split(/\r?\n/)) {
    const match = /^model\|([^|]+)\|(ok|down)\s*$/.exec(line);
    if (match) health.set(match[1]!, match[2] === "ok");
  }
  return health;
}

/**
 * Models whose API answered. Models on one port all answer when one runs there, so that port's
 * answer goes to the model DevBench started last, else to the first one in settings.
 */
export function readyModels(
  models: ReadonlyArray<MachineLocalModelConfig>,
  health: ReadonlyMap<string, boolean>,
  lastStarted: string | undefined,
): ReadonlyArray<MachineLocalModelStatus> {
  const owners = new Map<number, string>();
  for (const model of models) {
    if (health.get(model.id) !== true) continue;
    const port = localModelPort(model);
    if (!owners.has(port) || model.id === lastStarted) owners.set(port, model.id);
  }
  return models.map((model) => ({
    id: model.id,
    ready: owners.get(localModelPort(model)) === model.id,
  }));
}

const FAILURE_LIMIT = 500;

/**
 * Why a start or stop command failed: the `message` of a JSON answer on stdout, else the end of
 * stderr, else of stdout, else its exit code.
 */
export function commandFailure(input: {
  readonly stdout: string;
  readonly stderr: string;
  readonly exitCode: number | null;
  readonly timeoutMins: number;
}): string {
  if (input.exitCode === null) return `It did not finish within ${input.timeoutMins} minutes.`;
  const lines = input.stdout
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  for (const candidate of [input.stdout.trim(), ...lines.toReversed()]) {
    if (!candidate.startsWith("{")) continue;
    try {
      const parsed: unknown = JSON.parse(candidate);
      if (typeof parsed === "object" && parsed !== null && "message" in parsed) {
        const message = parsed.message;
        if (typeof message === "string" && message.trim() !== "") {
          return message.trim().slice(0, FAILURE_LIMIT);
        }
      }
    } catch {
      // Not JSON; the plain output below tells.
    }
  }
  const tail = (text: string) => text.trim().split(/\r?\n/).slice(-5).join("\n").trim();
  const said = tail(input.stderr) || tail(input.stdout);
  return said === "" ? `It exited with code ${input.exitCode}.` : said.slice(-FAILURE_LIMIT);
}
