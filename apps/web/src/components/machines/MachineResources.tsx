import type { MachineResources as Resources } from "@devbench/contracts";
import { useGT, plural, part } from "gt-react";

import { formatBytes } from "../../lib/formatBytes";
import { cn } from "../../lib/utils";
import { resourceTone, usedPercent } from "./machineResources.logic";

const FILL = { normal: "bg-muted-foreground", warning: "bg-warning", error: "bg-error" } as const;

function Meter(props: {
  readonly label: string;
  readonly percent: number | null;
  readonly value: string;
  /** A busy CPU or GPU is work being done, not a problem; a full disk or memory is. */
  readonly warns?: boolean;
}) {
  const tone = props.warns && props.percent !== null ? resourceTone(props.percent) : "normal";
  return (
    <div className="col-span-3 grid grid-cols-subgrid items-center">
      <dt className="text-muted-foreground">{props.label}</dt>
      <dd className="contents">
        <span
          aria-hidden
          className={cn(
            "h-[3px] overflow-hidden rounded-full bg-muted-foreground/20",
            props.percent === null && "invisible",
          )}
        >
          <span
            className={cn("block h-full rounded-full", FILL[tone])}
            style={{ width: `${props.percent ?? 0}%` }}
          />
        </span>
        <span className="text-end tabular-nums">{props.value}</span>
      </dd>
    </div>
  );
}

/** CPU, memory, GPU and disk use; what DevBench could not read is left out. */
export function MachineResources(props: {
  readonly resources: Resources;
  readonly className?: string;
}) {
  const gt = useGT();
  const { cpuPercent, cpuCount, memoryTotalBytes, memoryAvailableBytes } = props.resources;
  const { diskTotalBytes, diskFreeBytes, gpus = [] } = props.resources;
  const cores =
    cpuCount === undefined
      ? null
      : gt`${plural({ count: cpuCount }, { one: part`${{ count: cpuCount }} core`, other: part`${{ count: cpuCount }} cores` })}`;
  const join = (parts: ReadonlyArray<string | null>) =>
    parts.filter((part) => part !== null).join(" · ");
  return (
    <dl
      className={cn(
        "grid grid-cols-[auto_minmax(3rem,1fr)_auto] gap-x-3 gap-y-1 text-xs",
        props.className,
      )}
    >
      {cpuPercent !== undefined || cores !== null ? (
        <Meter
          label={gt({ context: "machine load row label" })`CPU`}
          percent={cpuPercent ?? null}
          value={join([cpuPercent === undefined ? null : `${Math.round(cpuPercent)}%`, cores])}
        />
      ) : null}
      {memoryTotalBytes !== undefined ? (
        <Meter
          label={gt({ context: "machine load row label" })`Memory`}
          percent={usedPercent(memoryTotalBytes, memoryAvailableBytes)}
          warns
          value={
            memoryAvailableBytes === undefined
              ? formatBytes(memoryTotalBytes)
              : `${formatBytes(memoryTotalBytes - memoryAvailableBytes)} / ${formatBytes(memoryTotalBytes)}`
          }
        />
      ) : null}
      {gpus.map((gpu, index) => (
        <Meter
          // oxlint-disable-next-line react/no-array-index-key -- GPUs have no id and keep their order.
          key={index}
          label={gt({ context: "machine load row label" })`GPU`}
          percent={gpu.percent ?? null}
          value={
            join([
              gpu.percent === undefined ? null : `${Math.round(gpu.percent)}%`,
              gpu.memoryTotalBytes === undefined || gpu.memoryUsedBytes === undefined
                ? null
                : `${formatBytes(gpu.memoryUsedBytes)} / ${formatBytes(gpu.memoryTotalBytes)}`,
              gpu.temperatureC === undefined ? null : `${gpu.temperatureC} °C`,
            ]) || gpu.name
          }
        />
      ))}
      {diskTotalBytes !== undefined && diskFreeBytes !== undefined ? (
        <Meter
          label={gt({ context: "machine load row label" })`Disk`}
          percent={usedPercent(diskTotalBytes, diskFreeBytes)}
          warns
          value={gt`${{ free: formatBytes(diskFreeBytes) }} free`}
        />
      ) : null}
    </dl>
  );
}
