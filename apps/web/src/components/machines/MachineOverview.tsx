import type { EnvironmentId, MachineConfig, MachineVmConfig } from "@devbench/contracts";
import { formatDuration } from "@devbench/shared/usageLimitsCopy";
import { T, useGT, useMessages } from "gt-react";
import { MonitorIcon, MoreVertical } from "lucide-react";
import type { ReactNode } from "react";

import { requestConfirmDialog } from "../../confirmDialog";
import { machineState } from "../settings/machinesSettings.logic";
import { Button } from "../ui/button";
import { Menu, MenuItem, MenuPopup, MenuSeparator, MenuTrigger } from "../ui/menu";
import { Spinner } from "../ui/spinner";
import { LocalModels } from "./LocalModels";
import { modelsStoppedByVm } from "./localModels.logic";
import type { MachineDisplayTarget } from "./MachineDisplayDialog";
import { MachineResources } from "./MachineResources";
import { MachineStatusText, VmStatusText } from "./MachineStatusText";
import type { useMachines } from "./useMachines";

type LiveMachines = ReturnType<typeof useMachines>;

async function confirmed(message: string) {
  return (await requestConfirmDialog(message, { variant: "destructive" })) === true;
}

/** One machine: whether it is on, what it uses, its screen and power, and the same for its VMs. */
export function MachineOverview(props: {
  readonly environmentId: EnvironmentId;
  readonly machine: MachineConfig;
  readonly live: LiveMachines;
  readonly onView: (target: MachineDisplayTarget) => void;
  /** More entries for the machine's menu. */
  readonly menuItems?: ReactNode;
  /** More buttons beside the machine's own. */
  readonly actions?: ReactNode;
  /** A line under the machine's name. */
  readonly description?: string;
}) {
  const gt = useGT();
  const resolve = useMessages();
  const { machine, live } = props;
  const entry = live.machines.find((candidate) => candidate.id === machine.id);
  const status = entry?.status ?? null;
  const state = machineState(status, machine.wakeOnLan !== undefined, entry?.activity);
  const busy = live.busy.has(machine.id);
  const changing = entry?.activity !== undefined;
  const online = status?.reachability === "online";
  const power = async (action: "shutdown" | "reboot") => {
    const vms = (status?.vms ?? [])
      .filter((vm) => vm.state === "running")
      .map((vm) => vm.label ?? vm.domain)
      .join(", ");
    const question =
      action === "shutdown"
        ? gt("Shut down {machine}?", { machine: machine.label })
        : gt("Restart {machine}?", { machine: machine.label });
    const message =
      vms === ""
        ? question
        : `${question}\n${gt("This also shuts down its running VMs: {vms}.", { vms })}`;
    if (await confirmed(message)) live.powerMachine(machine.id, machine.label, action);
  };
  return (
    <section aria-label={machine.label} className="min-w-0 space-y-2">
      <div className="flex min-h-7 items-center gap-2">
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-medium">{machine.label}</p>
          {props.description ? (
            <p className="truncate text-xs text-muted-foreground">{props.description}</p>
          ) : null}
        </div>
        {busy && !changing ? <Spinner size="xs" /> : null}
        <MachineStatusText state={state} />
        {online && (machine.display?.port ?? status?.host?.screenPort) !== undefined ? (
          <Button
            size="xs"
            variant="outline"
            aria-label={gt("Show the screen of {vm}", { vm: machine.label })}
            onClick={() =>
              props.onView({
                environmentId: props.environmentId,
                machineId: machine.id,
                vmId: null,
                label: machine.label,
              })
            }
          >
            <MonitorIcon /> <T>Screen</T>
          </Button>
        ) : null}
        {online ? (
          <Button
            size="xs"
            variant="outline"
            disabled={busy || changing}
            onClick={() => void power("shutdown")}
          >
            <T>Shut down</T>
          </Button>
        ) : machine.wakeOnLan !== undefined ? (
          <Button
            size="xs"
            variant="outline"
            disabled={busy || changing}
            onClick={() => live.wakeMachine(machine.id, machine.label)}
          >
            <T>Wake</T>
          </Button>
        ) : null}
        {props.actions}
        <Menu>
          <MenuTrigger
            render={
              <Button
                size="icon-xs"
                variant="ghost-muted"
                aria-label={gt("More for {name}", { name: machine.label })}
              />
            }
          >
            <MoreVertical />
          </MenuTrigger>
          <MenuPopup align="end">
            <MenuItem disabled={busy} onClick={() => live.checkAll([machine.id])}>
              <T>Check status</T>
            </MenuItem>
            <MenuItem
              variant="destructive"
              disabled={busy || changing || !online}
              onClick={() => void power("reboot")}
            >
              {gt("Restart", { $context: "verb, restarts a machine" })}
            </MenuItem>
            {props.menuItems ? (
              <>
                <MenuSeparator />
                {props.menuItems}
              </>
            ) : null}
          </MenuPopup>
        </Menu>
      </div>
      {state === "error" && status?.reason ? (
        <p className="break-words text-xs text-destructive">{status.reason}</p>
      ) : null}
      {online && status?.host ? (
        <>
          <p className="truncate text-xs text-muted-foreground">
            {[
              status.host.os,
              gt("up {duration}", {
                duration: formatDuration(status.host.uptimeSecs * 1000, resolve),
              }),
            ].join(" · ")}
          </p>
          <MachineResources resources={status.host} />
        </>
      ) : null}
      {online && status?.libvirt?.available === false && machine.vms.length > 0 ? (
        <p className="break-words text-xs text-destructive">{status.libvirt.reason}</p>
      ) : null}
      <LocalModels machine={machine} live={live} online={online} />
      {machine.vms.length > 0 ? (
        <ul className="space-y-3 border-l border-border/60 pt-1 pl-3">
          {machine.vms.map((vm) => (
            <VmRow
              key={vm.id}
              vm={vm}
              environmentId={props.environmentId}
              machine={machine}
              live={live}
              machineOnline={online}
              onView={props.onView}
            />
          ))}
        </ul>
      ) : null}
    </section>
  );
}

function VmRow(props: {
  readonly vm: MachineVmConfig;
  readonly environmentId: EnvironmentId;
  readonly machine: MachineConfig;
  readonly live: LiveMachines;
  readonly machineOnline: boolean;
  readonly onView: (target: MachineDisplayTarget) => void;
}) {
  const gt = useGT();
  const { vm, machine, live } = props;
  const entry = live.machines.find((candidate) => candidate.id === machine.id);
  const status = entry?.status?.vms.find((candidate) => candidate.vmId === vm.id);
  const activity = entry?.vms.find((candidate) => candidate.id === vm.id)?.activity;
  const state = props.machineOnline ? (status?.state ?? "unknown") : "unknown";
  const running = state === "running";
  const on = state !== "shut-off" && state !== "crashed" && state !== "unknown";
  const busy = live.busy.has(`${machine.id}/${vm.id}`);
  const details = [status?.address, ...(status?.resources?.gpus ?? []).map((gpu) => gpu.name)];
  const stopsModels = on ? [] : modelsStoppedByVm(entry, vm.id);
  const forceOff = async () => {
    const message = gt("Force off {vm}? This cuts its power, and unsaved work in it is lost.", {
      vm: vm.label,
    });
    if (await confirmed(message)) live.powerVm(machine.id, vm, "destroy");
  };
  return (
    <li className="space-y-1.5">
      <div className="flex min-h-6 items-center gap-2 text-xs">
        <span className="min-w-0 flex-1 truncate text-sm">{vm.label}</span>
        {busy && activity === undefined ? <Spinner size="xs" /> : null}
        {props.machineOnline ? <VmStatusText state={state} activity={activity} /> : null}
        {running && (vm.display ?? status?.screen) !== undefined ? (
          <Button
            size="xs"
            variant="outline"
            aria-label={gt("Show the screen of {vm}", { vm: vm.label })}
            onClick={() =>
              props.onView({
                environmentId: props.environmentId,
                machineId: machine.id,
                vmId: vm.id,
                label: vm.label,
              })
            }
          >
            <MonitorIcon /> <T>Screen</T>
          </Button>
        ) : null}
        {props.machineOnline ? (
          <>
            <Button
              size="xs"
              variant="outline"
              disabled={busy}
              onClick={() => live.powerVm(machine.id, vm, on ? "shutdown" : "start")}
            >
              {on ? <T>Shut down</T> : gt("Start", { $context: "verb, starts a virtual machine" })}
            </Button>
            <Menu>
              <MenuTrigger
                render={
                  <Button
                    size="icon-xs"
                    variant="ghost-muted"
                    disabled={!on || busy}
                    aria-label={gt("More for {name}", { name: vm.label })}
                  />
                }
              >
                <MoreVertical />
              </MenuTrigger>
              <MenuPopup align="end">
                <MenuItem
                  disabled={!running}
                  onClick={() => live.powerVm(machine.id, vm, "reboot")}
                >
                  {gt("Restart", { $context: "verb, restarts a machine" })}
                </MenuItem>
                <MenuItem variant="destructive" onClick={() => void forceOff()}>
                  <T>Force off</T>
                </MenuItem>
              </MenuPopup>
            </Menu>
          </>
        ) : null}
      </div>
      {props.machineOnline && stopsModels.length > 0 ? (
        <p className="text-xs text-muted-foreground">
          {gt("Starting {vm} stops {models}, since it needs the GPU.", {
            vm: vm.label,
            models: stopsModels.join(", "),
          })}
        </p>
      ) : null}
      {running && details.some(Boolean) ? (
        <p className="truncate text-xs text-muted-foreground">
          {details.filter(Boolean).join(" · ")}
        </p>
      ) : null}
      {running && status?.resources ? <MachineResources resources={status.resources} /> : null}
    </li>
  );
}
