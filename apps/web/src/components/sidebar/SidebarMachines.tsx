import type { MachineConfig } from "@devbench/contracts";
import { Link } from "@tanstack/react-router";
import { T, useGT } from "gt-react";
import { HardDriveIcon, RefreshCwIcon } from "lucide-react";
import { memo } from "react";

import { usePrimaryEnvironment } from "../../state/environments";
import { MachineStatusText, useVmStateLabel } from "../machines/MachineStatusText";
import { useMachines } from "../machines/useMachines";
import { machineState } from "../settings/machinesSettings.logic";
import { Button } from "../ui/button";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "../ui/popover";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { SidebarMenuButton, SidebarMenuItem } from "../ui/sidebar";
import { Spinner } from "../ui/spinner";

const EMPTY: ReadonlyArray<MachineConfig> = [];

/**
 * The primary environment's machines, one click away: whether each answers, a Wake button while
 * it sleeps, and its VMs with Start and Shut down. Hidden until a machine is set up.
 */
export const SidebarMachines = memo(function SidebarMachines() {
  const gt = useGT();
  const environment = usePrimaryEnvironment();
  const machines = environment?.serverConfig?.settings.machines ?? EMPTY;
  if (environment === null || machines.length === 0) return null;
  const label = gt("Machines");
  return (
    <SidebarMenuItem className="shrink-0">
      <Popover>
        <SharedTooltipTrigger
          render={<PopoverTrigger render={<SidebarMenuButton aria-label={label} size="icon" />} />}
          label={label}
        >
          <HardDriveIcon />
        </SharedTooltipTrigger>
        <PopoverPopup side="top" align="start" width="md" padding="compact">
          <MachinesPopover environmentId={environment.environmentId} machines={machines} />
        </PopoverPopup>
      </Popover>
    </SidebarMenuItem>
  );
});

function MachinesPopover(props: {
  readonly environmentId: Parameters<typeof useMachines>[0];
  readonly machines: ReadonlyArray<MachineConfig>;
}) {
  const gt = useGT();
  const vmState = useVmStateLabel();
  const live = useMachines(props.environmentId);
  const checking = props.machines.some((machine) => live.busy.has(machine.id));
  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <PopoverTitle>
          <T>Machines</T>
        </PopoverTitle>
        <Button
          size="icon-xs"
          variant="ghost-muted"
          aria-label={gt("Check all machines")}
          disabled={checking}
          onClick={() => live.checkAll(props.machines.map((machine) => machine.id))}
        >
          {checking ? <Spinner size="xs" /> : <RefreshCwIcon />}
        </Button>
      </div>
      <ul className="space-y-3">
        {props.machines.map((machine) => {
          const status = live.machines.find((entry) => entry.id === machine.id)?.status ?? null;
          const state = machineState(status, machine.wakeOnLan !== undefined);
          const busy = live.busy.has(machine.id);
          return (
            <li key={machine.id} className="space-y-1.5">
              <div className="flex min-h-6 items-center gap-2">
                <span className="min-w-0 flex-1 truncate text-sm">{machine.label}</span>
                {busy ? <Spinner size="xs" /> : <MachineStatusText state={state} />}
                {machine.wakeOnLan !== undefined && state !== "online" ? (
                  <Button
                    size="xs"
                    variant="outline"
                    disabled={busy}
                    onClick={() => live.wakeMachine(machine.id, machine.label)}
                  >
                    <T>Wake</T>
                  </Button>
                ) : null}
              </div>
              {state === "error" && status?.reason ? (
                <p className="break-words text-xs text-destructive">{status.reason}</p>
              ) : null}
              {state === "online" && machine.vms.length > 0 ? (
                <ul className="space-y-1 border-l border-border/60 pl-3">
                  {machine.vms.map((vm) => {
                    const vmStatus = status?.vms.find((entry) => entry.vmId === vm.id);
                    const running = vmStatus?.state === "running";
                    const vmBusy = live.busy.has(`${machine.id}/${vm.id}`);
                    return (
                      <li key={vm.id} className="flex min-h-6 items-center gap-2 text-xs">
                        <span className="min-w-0 flex-1 truncate">{vm.label}</span>
                        <span className="shrink-0 text-muted-foreground">
                          {vmState(vmStatus?.state ?? "unknown")}
                        </span>
                        <Button
                          size="xs"
                          variant="ghost"
                          disabled={vmBusy}
                          onClick={() =>
                            live.powerVm(machine.id, vm, running ? "shutdown" : "start")
                          }
                        >
                          {vmBusy ? <Spinner size="xs" /> : null}
                          {running ? (
                            <T>Shut down</T>
                          ) : (
                            gt("Start", { $context: "verb, starts a virtual machine" })
                          )}
                        </Button>
                      </li>
                    );
                  })}
                </ul>
              ) : null}
            </li>
          );
        })}
      </ul>
      {live.loaded &&
      props.machines.every(
        (machine) => !live.machines.find((entry) => entry.id === machine.id)?.status,
      ) ? (
        <p className="text-xs text-muted-foreground">
          <T>Not checked yet. Refresh to ask each machine.</T>
        </p>
      ) : null}
      <Link
        to="/settings/machines"
        className="block text-xs text-muted-foreground underline-offset-2 hover:underline"
      >
        <T>Machine settings</T>
      </Link>
    </div>
  );
}
