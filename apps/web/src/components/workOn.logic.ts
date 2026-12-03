import type { MachineConfig, ThreadWorkOn } from "@devbench/contracts";

export interface WorkOnOption {
  readonly value: string;
  readonly label: string;
  /** The label with the machine a VM runs on, for where the machine is not listed above it. */
  readonly path: string;
  /** The machine's first VM, directly below it. */
  readonly firstVm: boolean;
  readonly kind: "local" | "machine" | "vm";
  /** The VM's system, when its guest access says which one. */
  readonly os?: "windows" | "linux" | undefined;
  /** Why it cannot be chosen: agents may not run commands there, or the VM has no guest SSH. */
  readonly blocked: "agents" | "guest" | null;
}

const LOCAL = "local";

// Machine and VM ids contain no slash.
export const workOnValue = (workOn: ThreadWorkOn | null): string =>
  workOn === null
    ? LOCAL
    : workOn.vmId === undefined
      ? workOn.machineId
      : `${workOn.machineId}/${workOn.vmId}`;

export function workOnFromValue(value: string): ThreadWorkOn | null {
  if (value === LOCAL) return null;
  const [machineId, vmId] = value.split("/");
  return { machineId: machineId!, ...(vmId === undefined ? {} : { vmId }) };
}

/** This computer, then each machine followed by its VMs; a removed choice stays visible. */
export function workOnOptions(
  machines: ReadonlyArray<MachineConfig>,
  current: ThreadWorkOn | null,
  labels: { readonly local: string; readonly gone: string },
): ReadonlyArray<WorkOnOption> {
  const options: ReadonlyArray<WorkOnOption> = [
    {
      value: LOCAL,
      label: labels.local,
      path: labels.local,
      firstVm: false,
      kind: "local",
      blocked: null,
    },
    ...machines.flatMap((machine): ReadonlyArray<WorkOnOption> => {
      const blocked = machine.agentAccess.exec ? null : "agents";
      return [
        {
          value: workOnValue({ machineId: machine.id }),
          label: machine.label,
          path: machine.label,
          firstVm: false,
          kind: "machine",
          blocked,
        },
        ...machine.vms.map((vm, index): WorkOnOption => ({
          value: workOnValue({ machineId: machine.id, vmId: vm.id }),
          label: vm.label,
          path: `${machine.label} › ${vm.label}`,
          firstVm: index === 0,
          kind: "vm",
          os: vm.guest?.os,
          blocked: blocked ?? (vm.guest === undefined ? "guest" : null),
        })),
      ];
    }),
  ];
  const value = workOnValue(current);
  return options.some((option) => option.value === value)
    ? options
    : [
        ...options,
        {
          value,
          label: labels.gone,
          path: labels.gone,
          firstVm: false,
          kind: "machine",
          blocked: null,
        },
      ];
}
