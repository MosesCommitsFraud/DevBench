import type {
  DesktopShellProcessMetric,
  DesktopHostSnapshot,
  ResourceMonitorProcessSample,
  ResourceMonitorSnapshotEvent,
  ResourceMonitorAggregate,
  ResourceMonitorProcess,
  ResourceMonitorProcessCategory,
} from "@devbench/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";

export const MAX_DELTA_INTERVAL_MS = 30_000;
const SHELL_IDENTITY_TOLERANCE_MS = 2_000;
const SCRIPT_RUNTIME = /^(?:node|bun|deno)(?:\.exe)?$/;
const PROVIDER_GROUPS = [
  [/codex/, "codex"],
  [/claude/, "claude"],
  [/cursor/, "cursor"],
  [/opencode/, "opencode"],
  [/grok/, "grok"],
  [/antigravity|gemini/, "antigravity"],
] as const;

function providerProcessGroup(name: string, command: string) {
  const lowerName = name.toLowerCase();
  // A script provider has a runtime name. For other processes the name alone determines the group.
  const label = SCRIPT_RUNTIME.test(lowerName) ? command.toLowerCase() : lowerName;
  return PROVIDER_GROUPS.find(([pattern]) => pattern.test(label))?.[1];
}

export interface ProcessState {
  readonly process: ResourceMonitorProcess;
  readonly sampledAtMs: number;
}

export interface GroupCounters {
  readonly cpuTimeMs: number;
  readonly ioReadBytes: number;
  readonly ioWriteBytes: number;
  readonly processStarts: number;
  readonly processExits: number;
}

export interface SampleCounters {
  readonly backend: GroupCounters;
  readonly shell: GroupCounters;
  readonly monitor: GroupCounters;
  readonly allT3: GroupCounters;
}

export interface ProcessDelta {
  readonly identityKey: string;
  readonly category: ResourceMonitorProcessCategory;
  readonly cpuTimeMs: number;
  readonly ioReadBytes: number;
  readonly ioWriteBytes: number;
}

export interface MergeProcessesInput {
  readonly serverPid: number;
  readonly sidecarPid: Option.Option<number>;
  readonly fallbackSampledAtMs: number;
  readonly nativeSnapshot: Option.Option<ResourceMonitorSnapshotEvent>;
  readonly desktopSnapshot: Option.Option<DesktopHostSnapshot>;
  readonly shellRootPids?: ReadonlySet<number>;
  readonly shellRootStartTimes?: ReadonlyMap<number, number>;
  readonly previous: ReadonlyMap<string, ProcessState>;
  readonly counters: SampleCounters;
  readonly updatePrevious: boolean;
  readonly accumulateCounters?: boolean;
}

export interface MergeProcessesResult {
  readonly sampledAtMs: number;
  readonly processes: ReadonlyArray<ResourceMonitorProcess>;
  readonly previous: ReadonlyMap<string, ProcessState>;
  readonly counters: SampleCounters;
  readonly groups: {
    readonly backend: ResourceMonitorAggregate;
    readonly shell: ResourceMonitorAggregate;
    readonly monitor: ResourceMonitorAggregate;
    readonly allT3: ResourceMonitorAggregate;
  };
  readonly deltas: ReadonlyArray<ProcessDelta>;
}

const emptyGroupCounters = (): GroupCounters => ({
  cpuTimeMs: 0,
  ioReadBytes: 0,
  ioWriteBytes: 0,
  processStarts: 0,
  processExits: 0,
});

export const emptySampleCounters = (): SampleCounters => ({
  backend: emptyGroupCounters(),
  shell: emptyGroupCounters(),
  monitor: emptyGroupCounters(),
  allT3: emptyGroupCounters(),
});

export function processIdentityKey(pid: number, startTimeMs: number): string {
  return `${pid}:${startTimeMs}`;
}

function finiteNonNegative(value: number): number {
  return Number.isFinite(value) ? Math.max(0, value) : 0;
}

function categoryGroup(category: ResourceMonitorProcessCategory): "backend" | "shell" | "monitor" {
  if (category === "resource-monitor") return "monitor";
  if (category.startsWith("shell-")) return "shell";
  return "backend";
}

function shellCategory(metric: DesktopShellProcessMetric): ResourceMonitorProcessCategory {
  switch (metric.type) {
    case "Browser":
      return "shell-main";
    case "Tab":
      return "shell-renderer";
    case "GPU":
      return "shell-gpu";
    default:
      return "shell-utility";
  }
}

function inferredShellCategory(
  process: ResourceMonitorProcessSample,
): ResourceMonitorProcessCategory {
  if (process.desktopRole === "renderer") return "shell-renderer";
  if (process.desktopRole === "gpu") return "shell-gpu";
  const command = process.command.toLowerCase();
  if (command.includes("--type=renderer")) return "shell-renderer";
  if (command.includes("--type=gpu-process")) return "shell-gpu";
  return "shell-utility";
}

function matchShellMetric(
  process: ResourceMonitorProcessSample,
  metricsByPid: ReadonlyMap<number, DesktopShellProcessMetric>,
): DesktopShellProcessMetric | undefined {
  const metric = metricsByPid.get(process.pid);
  if (!metric) return undefined;
  return Math.abs(metric.creationTimeMs - process.startTimeMs) <= SHELL_IDENTITY_TOLERANCE_MS
    ? metric
    : undefined;
}

function syntheticNativeSample(
  metric: DesktopShellProcessMetric,
  sampledAtMs: number,
  previous: ProcessState | undefined,
): ResourceMonitorProcessSample {
  const cpuTimeMs =
    metric.cumulativeCpuSeconds !== undefined
      ? Math.max(0, Math.round(metric.cumulativeCpuSeconds * 1_000))
      : previous
        ? previous.process.cpuTimeMs +
          Math.max(0, ((sampledAtMs - previous.sampledAtMs) * metric.cpuPercent) / 100)
        : 0;
  return {
    pid: metric.pid,
    ppid: 0,
    startTimeMs: metric.creationTimeMs,
    runTimeMs: Math.max(0, sampledAtMs - metric.creationTimeMs),
    name: metric.name ?? metric.serviceName ?? metric.type,
    command: metric.name ?? metric.serviceName ?? metric.type,
    status: "Running",
    cpuPercent: metric.cpuPercent,
    cpuTimeMs,
    residentBytes: metric.workingSetBytes,
    virtualBytes: 0,
    ioReadBytes: 0,
    ioWriteBytes: 0,
    ioSemantics: "storage",
  };
}

function processDepths(
  processes: ReadonlyArray<ResourceMonitorProcessSample>,
  roots: ReadonlySet<number>,
): ReadonlyMap<number, number> {
  const childrenByParent = new Map<number, number[]>();
  for (const process of processes) {
    const children = childrenByParent.get(process.ppid) ?? [];
    children.push(process.pid);
    childrenByParent.set(process.ppid, children);
  }

  const depths = new Map<number, number>();
  const queue = [...roots].map((pid) => ({ pid, depth: 0 }));
  while (queue.length > 0) {
    const current = queue.shift();
    if (!current || depths.has(current.pid)) continue;
    depths.set(current.pid, current.depth);
    for (const childPid of childrenByParent.get(current.pid) ?? []) {
      queue.push({ pid: childPid, depth: current.depth + 1 });
    }
  }
  return depths;
}

function isShellDescendant(
  pid: number,
  processesByPid: ReadonlyMap<number, ResourceMonitorProcessSample>,
  shellPids: ReadonlySet<number>,
  serverPid: number,
): boolean {
  const visited = new Set<number>();
  let currentPid = pid;
  while (!visited.has(currentPid)) {
    visited.add(currentPid);
    // The backend's children belong to the backend even when the desktop shell launched it.
    if (currentPid === serverPid) return false;
    if (shellPids.has(currentPid)) return true;
    const current = processesByPid.get(currentPid);
    if (!current || current.ppid <= 0 || current.ppid === currentPid) return false;
    currentPid = current.ppid;
  }
  return false;
}

function hasShellAncestor(
  process: ResourceMonitorProcessSample,
  processesByPid: ReadonlyMap<number, ResourceMonitorProcessSample>,
  shellPids: ReadonlySet<number>,
): boolean {
  const visited = new Set<number>();
  let currentPid = process.ppid;
  while (currentPid > 0 && !visited.has(currentPid)) {
    visited.add(currentPid);
    if (shellPids.has(currentPid)) return true;
    const current = processesByPid.get(currentPid);
    if (!current || current.ppid === currentPid) return false;
    currentPid = current.ppid;
  }
  return false;
}

function orderProcessTree(
  processes: ReadonlyArray<ResourceMonitorProcess>,
  rootPids: ReadonlyArray<number>,
): ReadonlyArray<ResourceMonitorProcess> {
  const processesByPid = new Map(processes.map((process) => [process.identity.pid, process]));
  const childrenByParent = new Map<number, ResourceMonitorProcess[]>();
  for (const process of processes) {
    const children = childrenByParent.get(process.ppid) ?? [];
    children.push(process);
    childrenByParent.set(process.ppid, children);
  }
  for (const children of childrenByParent.values()) {
    children.sort((left, right) => left.identity.pid - right.identity.pid);
  }

  const ordered: ResourceMonitorProcess[] = [];
  const visited = new Set<number>();
  const visit = (process: ResourceMonitorProcess): void => {
    if (visited.has(process.identity.pid)) return;
    visited.add(process.identity.pid);
    ordered.push(process);
    for (const child of childrenByParent.get(process.identity.pid) ?? []) {
      visit(child);
    }
  };

  for (const rootPid of rootPids) {
    const root = processesByPid.get(rootPid);
    if (root) visit(root);
  }
  for (const process of processes.toSorted(
    (left, right) => left.depth - right.depth || left.identity.pid - right.identity.pid,
  )) {
    visit(process);
  }
  return ordered;
}

function delta(input: {
  readonly current: number;
  readonly previous: number;
  readonly elapsedMs: number;
}): number {
  if (
    input.elapsedMs <= 0 ||
    input.elapsedMs > MAX_DELTA_INTERVAL_MS ||
    input.current < input.previous
  ) {
    return 0;
  }
  return input.current - input.previous;
}

function incrementCounters(counters: GroupCounters, update: Partial<GroupCounters>): GroupCounters {
  return {
    cpuTimeMs: counters.cpuTimeMs + (update.cpuTimeMs ?? 0),
    ioReadBytes: counters.ioReadBytes + (update.ioReadBytes ?? 0),
    ioWriteBytes: counters.ioWriteBytes + (update.ioWriteBytes ?? 0),
    processStarts: counters.processStarts + (update.processStarts ?? 0),
    processExits: counters.processExits + (update.processExits ?? 0),
  };
}

function applyLifecycleCounters(input: {
  readonly counters: SampleCounters;
  readonly deltas: ReadonlyArray<ProcessDelta>;
  readonly current: ReadonlyMap<string, ProcessState>;
  readonly previous: ReadonlyMap<string, ProcessState>;
}): SampleCounters {
  let backend = input.counters.backend;
  let shell = input.counters.shell;
  let monitor = input.counters.monitor;
  let allT3 = input.counters.allT3;
  for (const processDelta of input.deltas) {
    const group = categoryGroup(processDelta.category);
    switch (group) {
      case "backend":
        backend = incrementCounters(backend, processDelta);
        break;
      case "shell":
        shell = incrementCounters(shell, processDelta);
        break;
      case "monitor":
        monitor = incrementCounters(monitor, processDelta);
        break;
    }
    allT3 = incrementCounters(allT3, processDelta);
  }

  for (const [identityKey, current] of input.current) {
    if (input.previous.has(identityKey)) continue;
    const group = categoryGroup(current.process.category);
    switch (group) {
      case "backend":
        backend = incrementCounters(backend, { processStarts: 1 });
        break;
      case "shell":
        shell = incrementCounters(shell, { processStarts: 1 });
        break;
      case "monitor":
        monitor = incrementCounters(monitor, { processStarts: 1 });
        break;
    }
    allT3 = incrementCounters(allT3, { processStarts: 1 });
  }

  for (const [identityKey, previous] of input.previous) {
    if (input.current.has(identityKey)) continue;
    const group = categoryGroup(previous.process.category);
    switch (group) {
      case "backend":
        backend = incrementCounters(backend, { processExits: 1 });
        break;
      case "shell":
        shell = incrementCounters(shell, { processExits: 1 });
        break;
      case "monitor":
        monitor = incrementCounters(monitor, { processExits: 1 });
        break;
    }
    allT3 = incrementCounters(allT3, { processExits: 1 });
  }

  return { backend, shell, monitor, allT3 };
}

function aggregate(
  processes: ReadonlyArray<ResourceMonitorProcess>,
  counters: GroupCounters,
): ResourceMonitorAggregate {
  return {
    processCount: processes.length,
    currentCpuPercent: processes.reduce((total, process) => total + process.cpuPercent, 0),
    cpuTimeMs: counters.cpuTimeMs,
    currentRssBytes: processes.reduce((total, process) => total + process.residentBytes, 0),
    peakRssBytes: processes.reduce((total, process) => total + process.peakResidentBytes, 0),
    ioReadBytes: counters.ioReadBytes,
    ioWriteBytes: counters.ioWriteBytes,
    ioReadBytesPerSecond: processes.reduce(
      (total, process) => total + process.ioReadBytesPerSecond,
      0,
    ),
    ioWriteBytesPerSecond: processes.reduce(
      (total, process) => total + process.ioWriteBytesPerSecond,
      0,
    ),
    processStarts: counters.processStarts,
    processExits: counters.processExits,
  };
}

export function mergeProcesses(input: MergeProcessesInput): MergeProcessesResult {
  const nativeProcesses = Option.match(input.nativeSnapshot, {
    onNone: () => [] as ReadonlyArray<ResourceMonitorProcessSample>,
    onSome: (snapshot) => snapshot.processes,
  });
  const shellMetrics = Option.match(input.desktopSnapshot, {
    onNone: () => [] as ReadonlyArray<DesktopShellProcessMetric>,
    onSome: (snapshot) => snapshot.shellProcesses,
  });
  const sampledAtMs = Option.match(input.nativeSnapshot, {
    onNone: () =>
      Option.match(input.desktopSnapshot, {
        onNone: () => input.fallbackSampledAtMs,
        onSome: (snapshot) => snapshot.sampledAtUnixMs,
      }),
    onSome: (native) =>
      Option.match(input.desktopSnapshot, {
        onNone: () => native.sampledAtUnixMs,
        onSome: (desktop) => Math.max(native.sampledAtUnixMs, desktop.sampledAtUnixMs),
      }),
  });
  const nativeSampledAtMs = Option.map(
    input.nativeSnapshot,
    (snapshot) => snapshot.sampledAtUnixMs,
  );
  const desktopSampledAtMs = Option.map(
    input.desktopSnapshot,
    (snapshot) => snapshot.sampledAtUnixMs,
  );
  const nativeProcessPids = new Set(nativeProcesses.map((process) => process.pid));
  const nativeByPid = new Map(nativeProcesses.map((process) => [process.pid, process]));
  const metricsByPid = new Map<number, DesktopShellProcessMetric>();
  for (const metric of shellMetrics) {
    const nativeProcess = nativeByPid.get(metric.pid);
    if (!nativeProcess) {
      nativeByPid.set(
        metric.pid,
        syntheticNativeSample(
          metric,
          Option.getOrElse(desktopSampledAtMs, () => sampledAtMs),
          input.previous.get(processIdentityKey(metric.pid, metric.creationTimeMs)),
        ),
      );
      metricsByPid.set(metric.pid, metric);
      continue;
    }
    if (
      Math.abs(metric.creationTimeMs - nativeProcess.startTimeMs) <= SHELL_IDENTITY_TOLERANCE_MS
    ) {
      metricsByPid.set(metric.pid, metric);
    }
  }
  const processes = [...nativeByPid.values()];
  const processesByPid = new Map(processes.map((process) => [process.pid, process]));
  const requestedShellRootPids = input.shellRootPids ?? new Set<number>();
  const explicitShellRootPids = new Set(
    [...requestedShellRootPids].filter((pid) => {
      const process = processesByPid.get(pid);
      if (!process) return false;
      const expectedStartTime = input.shellRootStartTimes?.get(pid);
      if (expectedStartTime !== undefined) {
        return Math.abs(process.startTimeMs - expectedStartTime) <= SHELL_IDENTITY_TOLERANCE_MS;
      }
      if (metricsByPid.has(pid)) return true;
      return [...input.previous.values()].some(
        (previous) =>
          previous.process.category === "shell-main" &&
          previous.process.identity.pid === pid &&
          previous.process.identity.startTimeMs === process.startTimeMs,
      );
    }),
  );
  const shellPids = new Set([...metricsByPid.keys(), ...explicitShellRootPids]);
  const shellRootPids = [
    ...explicitShellRootPids,
    ...[...shellPids]
      .filter((pid) => {
        if (explicitShellRootPids.has(pid)) return false;
        const process = processesByPid.get(pid);
        return process === undefined ? true : !hasShellAncestor(process, processesByPid, shellPids);
      })
      .toSorted((left, right) => left - right),
  ].filter((pid, index, values) => values.indexOf(pid) === index);
  const rootPids = [input.serverPid, ...shellRootPids];
  const roots = new Set(rootPids);
  const depths = processDepths(processes, roots);
  const childrenByParent = new Map<number, number[]>();
  for (const process of processes) {
    const children = childrenByParent.get(process.ppid) ?? [];
    children.push(process.pid);
    childrenByParent.set(process.ppid, children);
  }

  const nextPrevious = new Map<string, ProcessState>();
  const processDeltas: ProcessDelta[] = [];
  const normalized = processes.map((process): ResourceMonitorProcess => {
    const identityKey = processIdentityKey(process.pid, process.startTimeMs);
    const previous = input.previous.get(identityKey);
    const counterSampledAtMs = nativeProcessPids.has(process.pid)
      ? Option.getOrElse(nativeSampledAtMs, () => sampledAtMs)
      : Option.getOrElse(desktopSampledAtMs, () => sampledAtMs);
    const elapsedMs = previous ? counterSampledAtMs - previous.sampledAtMs : 0;
    const cpuTimeDelta = previous
      ? delta({
          current: process.cpuTimeMs,
          previous: previous.process.cpuTimeMs,
          elapsedMs,
        })
      : 0;
    const ioReadDelta = previous
      ? delta({
          current: process.ioReadBytes,
          previous: previous.process.ioReadBytes,
          elapsedMs,
        })
      : 0;
    const ioWriteDelta = previous
      ? delta({
          current: process.ioWriteBytes,
          previous: previous.process.ioWriteBytes,
          elapsedMs,
        })
      : 0;
    const shellMetric = matchShellMetric(process, metricsByPid);
    const category: ResourceMonitorProcessCategory =
      process.pid === input.serverPid
        ? "server"
        : Option.contains(input.sidecarPid, process.pid)
          ? "resource-monitor"
          : explicitShellRootPids.has(process.pid)
            ? "shell-main"
            : shellMetric
              ? shellCategory(shellMetric)
              : isShellDescendant(process.pid, processesByPid, shellPids, input.serverPid)
                ? inferredShellCategory(process)
                : "server-child";
    const firstSeenAt = previous?.process.firstSeenAt ?? DateTime.makeUnsafe(sampledAtMs);
    const preservePreviousRates = !input.updatePrevious && previous !== undefined;
    const cpuPercent = preservePreviousRates
      ? previous.process.cpuPercent
      : previous && elapsedMs > 0 && elapsedMs <= MAX_DELTA_INTERVAL_MS
        ? (cpuTimeDelta / elapsedMs) * 100
        : finiteNonNegative(process.cpuPercent);
    const normalizedProcess: ResourceMonitorProcess = {
      identity: {
        pid: process.pid,
        startTimeMs: process.startTimeMs,
      },
      ppid: process.ppid,
      childPids: [...(childrenByParent.get(process.pid) ?? [])].toSorted(
        (left, right) => left - right,
      ),
      depth: depths.get(process.pid) ?? 0,
      name: process.name,
      // Older monitors include arguments in command. Expose only names and fixed provider labels.
      command: SCRIPT_RUNTIME.test(process.name.toLowerCase())
        ? (providerProcessGroup(process.name, process.command) ?? process.name)
        : process.name,
      status: process.status,
      category,
      ...(shellMetric ? { shellType: shellMetric.type } : {}),
      ...(shellMetric?.serviceName ? { shellServiceName: shellMetric.serviceName } : {}),
      cpuPercent: finiteNonNegative(cpuPercent),
      cpuTimeMs: process.cpuTimeMs,
      residentBytes: process.residentBytes,
      peakResidentBytes: Math.max(
        process.residentBytes,
        shellMetric?.peakWorkingSetBytes ?? 0,
        previous?.process.peakResidentBytes ?? 0,
      ),
      virtualBytes: process.virtualBytes,
      ioReadBytes: process.ioReadBytes,
      ioWriteBytes: process.ioWriteBytes,
      ioReadBytesPerSecond: preservePreviousRates
        ? previous.process.ioReadBytesPerSecond
        : elapsedMs > 0
          ? finiteNonNegative((ioReadDelta * 1_000) / elapsedMs)
          : 0,
      ioWriteBytesPerSecond: preservePreviousRates
        ? previous.process.ioWriteBytesPerSecond
        : elapsedMs > 0
          ? finiteNonNegative((ioWriteDelta * 1_000) / elapsedMs)
          : 0,
      ioSemantics: process.ioSemantics,
      ...(shellMetric ? { idleWakeupsPerSecond: shellMetric.idleWakeupsPerSecond } : {}),
      runTimeMs: process.runTimeMs,
      firstSeenAt,
      lastSeenAt: DateTime.makeUnsafe(sampledAtMs),
    };
    nextPrevious.set(identityKey, {
      process: normalizedProcess,
      sampledAtMs: counterSampledAtMs,
    });
    processDeltas.push({
      identityKey,
      category,
      cpuTimeMs: cpuTimeDelta,
      ioReadBytes: ioReadDelta,
      ioWriteBytes: ioWriteDelta,
    });
    return normalizedProcess;
  });
  const ordered = orderProcessTree(normalized, rootPids);

  const counters =
    input.updatePrevious && input.accumulateCounters !== false
      ? applyLifecycleCounters({
          counters: input.counters,
          deltas: processDeltas,
          current: nextPrevious,
          previous: input.previous,
        })
      : input.counters;
  const backendProcesses = ordered.filter(
    (process) => categoryGroup(process.category) === "backend",
  );
  const shellProcesses = ordered.filter((process) => categoryGroup(process.category) === "shell");
  const monitorProcesses = ordered.filter(
    (process) => categoryGroup(process.category) === "monitor",
  );

  return {
    sampledAtMs,
    processes: ordered,
    previous: input.updatePrevious ? nextPrevious : input.previous,
    counters,
    groups: {
      backend: aggregate(backendProcesses, counters.backend),
      shell: aggregate(shellProcesses, counters.shell),
      monitor: aggregate(monitorProcesses, counters.monitor),
      allT3: aggregate(ordered, counters.allT3),
    },
    deltas: processDeltas,
  };
}
