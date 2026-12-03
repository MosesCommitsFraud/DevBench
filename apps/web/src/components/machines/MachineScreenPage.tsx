import type { EnvironmentId } from "@devbench/contracts";

import { useServerConfigs } from "../../state/entities";
import { MachineDisplayView } from "./MachineDisplayView";

/** A machine's or VM's screen filling its own window. */
export function MachineScreenPage(props: {
  readonly environmentId: EnvironmentId;
  readonly machineId: string;
  readonly vmId: string | null;
}) {
  const machine = useServerConfigs()
    .get(props.environmentId)
    ?.settings.machines.find((candidate) => candidate.id === props.machineId);
  const vm = machine?.vms.find((candidate) => candidate.id === props.vmId);
  return (
    <main className="h-dvh w-full bg-background text-foreground">
      <MachineDisplayView
        environmentId={props.environmentId}
        machineId={props.machineId}
        vmId={props.vmId}
        label={vm?.label ?? machine?.label ?? props.machineId}
        active
        ownWindow
      />
    </main>
  );
}
