import type { EnvironmentId } from "@devbench/contracts";
import { HardDriveIcon, MonitorIcon } from "lucide-react";

import { useServerConfigs } from "../../state/entities";
import { LinuxIcon, WindowsIcon } from "../Icons";
import { machinePlace, type MachinePlaceKind } from "./machinePlace.logic";

const ICONS = {
  machine: HardDriveIcon,
  vm: MonitorIcon,
  windows: WindowsIcon,
  linux: LinuxIcon,
} as const;

function MachinePlaceIcon(props: { readonly kind: MachinePlaceKind; readonly className?: string }) {
  const Icon = ICONS[props.kind];
  return <Icon className={props.className} aria-hidden />;
}

/** Names the machine or VM a tool call ran on, so it stands apart from work on this computer. */
export function MachinePlaceBadge(props: {
  readonly environmentId: EnvironmentId;
  readonly target: { readonly machineId: string; readonly vmId?: string };
}) {
  const machines = useServerConfigs().get(props.environmentId)?.settings.machines ?? [];
  const place = machinePlace(machines, props.target);
  return (
    <span className="inline-flex max-w-56 shrink-0 items-center gap-1 rounded-sm bg-muted px-1.5 align-middle text-xs leading-5 text-muted-foreground">
      <MachinePlaceIcon kind={place.kind} className="size-3 shrink-0" />
      <span className="truncate">{place.label}</span>
    </span>
  );
}
