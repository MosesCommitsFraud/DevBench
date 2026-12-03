import type { MachineConfig } from "@devbench/contracts";

export type MachinePlaceKind = "machine" | "windows" | "linux" | "vm";

export interface MachinePlace {
  readonly kind: MachinePlaceKind;
  readonly label: string;
}

const named = <Item extends { readonly id: string; readonly label: string }>(
  items: ReadonlyArray<Item>,
  name: string,
) =>
  items.find((item) => item.id === name) ??
  items.find((item) => item.label.toLowerCase() === name.toLowerCase());

/** How a machine or VM an agent named is shown; a removed one keeps the name the agent used. */
export function machinePlace(
  machines: ReadonlyArray<MachineConfig>,
  target: { readonly machineId: string; readonly vmId?: string },
): MachinePlace {
  const machine = named(machines, target.machineId);
  const machineLabel = machine?.label ?? target.machineId;
  if (target.vmId === undefined) return { kind: "machine", label: machineLabel };
  const vm = named(machine?.vms ?? [], target.vmId);
  return {
    kind: vm?.guest?.os ?? "vm",
    label: `${machineLabel} › ${vm?.label ?? target.vmId}`,
  };
}
