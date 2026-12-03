import type { MachineConfig, ThreadWorkOn } from "@devbench/contracts";

/**
 * What a turn's agent is told about where the user wants its work done, or null when the thread
 * never left this computer. Every turn carries it, so it survives compaction and provider switches.
 */
export function workOnNote(
  workOn: ThreadWorkOn | null | undefined,
  machines: ReadonlyArray<MachineConfig>,
): string | null {
  if (workOn === undefined) return null;
  if (workOn === null) {
    return "[DevBench: Work on this computer again, not on a machine chosen earlier in this thread.]";
  }
  const machine = machines.find((candidate) => candidate.id === workOn.machineId);
  const vm = machine?.vms.find((candidate) => candidate.id === workOn.vmId);
  const missing =
    machine === undefined || (workOn.vmId !== undefined && vm === undefined)
      ? "it is no longer in Settings > Machines"
      : !machine.agentAccess.exec
        ? `agents may not run commands on ${machine.label} (Settings > Machines)`
        : vm !== undefined && vm.guest === undefined
          ? `${vm.label} has no guest access in Settings > Machines`
          : null;
  if (machine === undefined || missing !== null) {
    return `[DevBench: The user chose to work on ${vm?.label ?? machine?.label ?? workOn.machineId}, but ${missing}. Tell them and stop; do not do the work on this computer instead.]`;
  }
  const target =
    vm === undefined
      ? `the machine ${machine.label} (machineId ${machine.id})`
      : `${vm.label}, a ${vm.guest?.os} VM on ${machine.label} (machineId ${machine.id}, vmId ${vm.id})`;
  const start = machine.agentAccess.power
    ? ` If it is off, start it with machine_wake${vm === undefined ? "" : " and vm_action"}.`
    : " If it is off, ask the user to start it.";
  const screen =
    (vm === undefined ? machine.display : vm.display) !== undefined && machine.agentAccess.control
      ? " Use vm_screenshot and vm_act for its screen."
      : "";
  return `[DevBench: The user wants this thread's work done on ${target}. Clone or pull the repository there and edit, build, run and test there with machine_exec. The checkout on this computer is not the working copy; do not change it.${start} Commands time out after 60 seconds by default, so set timeoutSecs or run long ones in the background.${screen} If these tools are missing, tell the user and stop.]`;
}
