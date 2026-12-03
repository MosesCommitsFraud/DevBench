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
  const ids = `machineId ${machine.id}${vm === undefined ? "" : `, vmId ${vm.id}`}`;
  const windows = vm?.guest?.os === "windows";
  const screen = machine.agentAccess.control
    ? " Use vm_screenshot and vm_act when the work needs its screen, for example to test an app."
    : "";
  const long = windows
    ? "start longer ones detached with Invoke-CimMethod Win32_Process Create, writing to a log file"
    : "start longer ones detached with nohup, writing to a log file";
  return `[DevBench: The user wants this thread's work done on ${target}. Treat it as your computer: run every command with machine_exec (${windows ? "Windows PowerShell" : "its login shell"}) and read and edit files with machine_read_file and machine_write_file, always with ${ids}. Use the checkout on this computer only to read its git remote and branch; do not change it. Clone or pull that repository there, and commit and push from there when the user wants it. If a tool the work needs is missing there, ask the user before you install it.${start} Commands time out after 60 seconds unless you set timeoutSecs (at most 600); ${long}.${screen} If these tools are missing, tell the user and stop.]`;
}
