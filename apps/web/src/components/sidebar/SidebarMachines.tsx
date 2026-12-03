import type { MachineConfig } from "@devbench/contracts";
import { Link, useParams } from "@tanstack/react-router";
import { T, useGT } from "gt-react";
import { HardDriveIcon } from "lucide-react";
import { memo, useState } from "react";

import { useRightPanelStore } from "../../rightPanelStore";
import { usePrimaryEnvironment } from "../../state/environments";
import { resolveThreadRouteTarget } from "../../threadRoutes";
import { MachineDisplayDialog, type MachineDisplayTarget } from "../machines/MachineDisplayDialog";
import { MachineOverview } from "../machines/MachineOverview";
import { useMachines } from "../machines/useMachines";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "../ui/popover";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { SidebarMenuButton, SidebarMenuItem } from "../ui/sidebar";

const EMPTY: ReadonlyArray<MachineConfig> = [];

/**
 * The primary environment's machines, one click away: what each uses, its screen and power, and
 * the same for its VMs. Hidden until a machine is set up.
 */
export const SidebarMachines = memo(function SidebarMachines() {
  const gt = useGT();
  const environment = usePrimaryEnvironment();
  const machines = environment?.serverConfig?.settings.machines ?? EMPTY;
  const route = resolveThreadRouteTarget(useParams({ strict: false }));
  const [open, setOpen] = useState(false);
  const [viewing, setViewing] = useState<MachineDisplayTarget | null>(null);
  if (environment === null || machines.length === 0) return null;
  const label = gt("Machines");
  // Beside the open thread when there is one; over the page otherwise.
  const view = (target: MachineDisplayTarget) => {
    setOpen(false);
    if (route?.kind !== "server") {
      setViewing(target);
      return;
    }
    useRightPanelStore.getState().openMachineDisplay(route.threadRef, {
      environmentId: target.environmentId,
      machineId: target.machineId,
      vmId: target.vmId,
      title: target.label,
    });
  };
  return (
    <SidebarMenuItem className="shrink-0">
      <MachineDisplayDialog target={viewing} onClose={() => setViewing(null)} />
      <Popover open={open} onOpenChange={setOpen}>
        <SharedTooltipTrigger
          render={<PopoverTrigger render={<SidebarMenuButton aria-label={label} size="icon" />} />}
          label={label}
        >
          <HardDriveIcon />
        </SharedTooltipTrigger>
        <PopoverPopup side="top" align="start" width="xl" padding="compact">
          <MachinesPopover
            environmentId={environment.environmentId}
            machines={machines}
            onView={view}
          />
        </PopoverPopup>
      </Popover>
    </SidebarMenuItem>
  );
});

function MachinesPopover(props: {
  readonly environmentId: NonNullable<Parameters<typeof useMachines>[0]>;
  readonly machines: ReadonlyArray<MachineConfig>;
  readonly onView: (target: MachineDisplayTarget) => void;
}) {
  const live = useMachines(
    props.environmentId,
    props.machines.map((machine) => machine.id),
  );
  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <PopoverTitle>
          <T>Machines</T>
        </PopoverTitle>
        <Link
          to="/settings/machines"
          className="text-xs text-muted-foreground underline-offset-2 hover:underline"
        >
          <T>Machine settings</T>
        </Link>
      </div>
      <div className="space-y-4">
        {props.machines.map((machine) => (
          <MachineOverview
            key={machine.id}
            environmentId={props.environmentId}
            machine={machine}
            live={live}
            onView={props.onView}
          />
        ))}
      </div>
    </div>
  );
}
