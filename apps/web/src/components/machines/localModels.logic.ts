import { type MachineListEntry, gpuOwner, gpuVmsHolding } from "@devbench/contracts";

export type LocalModelState = "ready" | "starting" | "stopping" | "stopped";

export interface LocalModelRow {
  readonly id: string;
  readonly label: string;
  readonly port: number;
  readonly state: LocalModelState;
  readonly failure?: string;
}

/** A machine's local models as the overview shows them. */
export function localModelRows(entry: MachineListEntry | undefined): ReadonlyArray<LocalModelRow> {
  if (entry === undefined) return [];
  const online = entry.status?.reachability === "online";
  return entry.localModels.map((model) => {
    const ready = entry.status?.localModels?.some(
      (status) => status.id === model.id && status.ready,
    );
    const state: LocalModelState =
      model.activity === "starting" || model.activity === "stopping"
        ? model.activity
        : online && ready === true
          ? "ready"
          : "stopped";
    return {
      id: model.id,
      label: model.label,
      port: model.port,
      state,
      ...(model.failure === undefined ? {} : { failure: model.failure }),
    };
  });
}

/** The names of the VMs holding the GPU now, which keep every model from starting. */
export function gpuBlockers(entry: MachineListEntry | undefined): ReadonlyArray<string> {
  return gpuVmsHolding(entry?.status).map((vm) => vm.label ?? vm.domain);
}

export type GpuOwnerView =
  | { readonly kind: "host"; readonly driver?: string | undefined }
  | { readonly kind: "vm"; readonly label: string }
  | { readonly kind: "detached" };

/** Who has the GPU, with the VM's name from settings; undefined when no VM passes one through. */
export function gpuOwnerView(entry: MachineListEntry | undefined): GpuOwnerView | undefined {
  const owner = gpuOwner(entry?.status);
  if (owner === undefined || owner.kind !== "vm") return owner;
  const vm = entry?.vms.find((candidate) => candidate.id === owner.vmId);
  return { kind: "vm", label: vm?.label ?? owner.domain };
}

/** The models that starting this VM stops, since it takes the GPU from them. */
export function modelsStoppedByVm(
  entry: MachineListEntry | undefined,
  vmId: string,
): ReadonlyArray<string> {
  const vm = entry?.status?.vms.find((candidate) => candidate.vmId === vmId);
  if (vm?.usesGpu !== true) return [];
  return localModelRows(entry)
    .filter((model) => model.state === "ready" || model.state === "starting")
    .map((model) => model.label);
}
