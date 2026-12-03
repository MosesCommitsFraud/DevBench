import type { MachineActivity, MachineConfig, MachineStatus } from "@devbench/contracts";

export interface ActivityRecord {
  readonly kind: MachineActivity;
  readonly startedAt: number;
  /** When it stops being shown, however it went. */
  readonly until: number;
  /** A restarting VM's guest has stopped answering. */
  readonly wentDown?: boolean;
}

const MACHINE_ACTIVITY_MS = 5 * 60_000;
const VM_ACTIVITY_MS = 2 * 60_000;

export const machineActivity = (kind: MachineActivity, now: number): ActivityRecord => ({
  kind,
  startedAt: now,
  until: now + MACHINE_ACTIVITY_MS,
});

export const vmActivity = (kind: MachineActivity, now: number): ActivityRecord => ({
  kind,
  startedAt: now,
  until: now + VM_ACTIVITY_MS,
});

/** The machine's activity after this status, or undefined once it is done. */
export function settleMachine(
  record: ActivityRecord,
  status: MachineStatus,
): ActivityRecord | undefined {
  if (status.checkedAt >= record.until) return undefined;
  // A check from before the action says nothing about it.
  if (status.checkedAt < record.startedAt) return record;
  const online = status.reachability === "online";
  const elapsedSecs = (status.checkedAt - record.startedAt) / 1000;
  switch (record.kind) {
    case "starting":
      return online ? undefined : record;
    case "stopping":
      return status.reachability === "offline" ? undefined : record;
    case "restarting":
      return online && status.host !== undefined && status.host.uptimeSecs < elapsedSecs
        ? undefined
        : record;
  }
}

/** The same for one of its VMs. A guest DevBench can reach counts as up once it answers. */
export function settleVm(
  record: ActivityRecord,
  status: MachineStatus,
  vm: MachineConfig["vms"][number],
): ActivityRecord | undefined {
  if (status.checkedAt >= record.until || status.reachability === "offline") return undefined;
  if (status.checkedAt < record.startedAt || status.reachability === "error") return record;
  const current = status.vms.find((entry) => entry.vmId === vm.id);
  const running = current?.state === "running";
  const up = running && (vm.guest === undefined || current.guestAnswered === true);
  switch (record.kind) {
    case "starting":
      return up ? undefined : record;
    case "stopping":
      return current?.state === "shut-off" || current?.state === "crashed" ? undefined : record;
    case "restarting":
      if (!up) return { ...record, wentDown: true };
      return record.wentDown ? undefined : record;
  }
}
