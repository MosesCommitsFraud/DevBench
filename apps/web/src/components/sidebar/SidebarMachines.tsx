import type { MachineConfig } from "@devbench/contracts";
import { Link, useParams } from "@tanstack/react-router";
import { T, useGT } from "gt-react";
import { HardDriveIcon } from "lucide-react";
import { memo, useState } from "react";

import { cn } from "../../lib/utils";

import { useRightPanelStore } from "../../rightPanelStore";
import { usePrimaryEnvironment } from "../../state/environments";
import { resolveThreadRouteTarget } from "../../threadRoutes";
import { MachineDisplayDialog, type MachineDisplayTarget } from "../machines/MachineDisplayDialog";
import { MachineOverview } from "../machines/MachineOverview";
import { MachineStatusText } from "../machines/MachineStatusText";
import { useMachines } from "../machines/useMachines";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "../ui/popover";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { SidebarMenuButton, SidebarMenuItem } from "../ui/sidebar";

const EMPTY: ReadonlyArray<MachineConfig> = [];

export function useSidebarMachines() {
  const environment = usePrimaryEnvironment();
  return { environment, machines: environment?.serverConfig?.settings.machines ?? EMPTY };
}

/**
 * The primary environment's machines, one click away: what each uses, its screen and power, and
 * the same for its VMs. Its dot is green while a machine is on. Hidden until a machine is set up.
 */
export const SidebarMachines = memo(function SidebarMachines() {
  const gt = useGT();
  const { environment, machines } = useSidebarMachines();
  const entries = useMachines(
    machines.length === 0 ? null : (environment?.environmentId ?? null),
  ).machines;
  const anyOnline = entries.some((entry) => entry.status?.reachability === "online");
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
          <span className="relative">
            <HardDriveIcon className="size-4" />
            <span
              aria-hidden
              className={cn(
                "absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full ring-2 ring-sidebar",
                anyOnline ? "bg-success" : "hidden",
              )}
            />
          </span>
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

/** A line for each machine or VM that is starting, shutting down or restarting. */
export const SidebarMachineActivity = memo(function SidebarMachineActivity() {
  const environment = usePrimaryEnvironment();
  const configured = (environment?.serverConfig?.settings.machines.length ?? 0) > 0;
  const { machines } = useMachines(configured ? (environment?.environmentId ?? null) : null);
  const changing = machines.flatMap((machine) =>
    [
      { key: machine.id, label: machine.label, activity: machine.activity },
      ...machine.vms.map((vm) => ({
        key: `${machine.id}/${vm.id}`,
        label: vm.label,
        activity: vm.activity,
      })),
    ].flatMap(({ key, label, activity }) =>
      activity === undefined ? [] : [{ key, label, activity }],
    ),
  );
  return (
    <ul aria-live="polite" className={cn("space-y-1 px-2 py-1", changing.length === 0 && "hidden")}>
      {changing.map(({ key, label, activity }) => (
        <li key={key} className="flex items-center gap-2 text-xs">
          <HardDriveIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1 truncate">{label}</span>
          <MachineStatusText state={activity} />
        </li>
      ))}
    </ul>
  );
});

function MachinesPopover(props: {
  readonly environmentId: NonNullable<Parameters<typeof useMachines>[0]>;
  readonly machines: ReadonlyArray<MachineConfig>;
  readonly onView: (target: MachineDisplayTarget) => void;
}) {
  const live = useMachines(props.environmentId, true);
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
