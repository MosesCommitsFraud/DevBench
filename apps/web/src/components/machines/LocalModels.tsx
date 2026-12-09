import type { MachineConfig } from "@devbench/contracts";
import { T, useGT } from "gt-react";

import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import {
  type GpuOwnerView,
  type LocalModelRow,
  type LocalModelState,
  gpuBlockers,
  gpuOwnerView,
  localModelRows,
} from "./localModels.logic";
import type { useMachines } from "./useMachines";

type LiveMachines = ReturnType<typeof useMachines>;

/** The machine's local models, who has its GPU, and starting or stopping them. */
export function LocalModels(props: {
  readonly machine: MachineConfig;
  readonly live: LiveMachines;
  readonly online: boolean;
}) {
  const gt = useGT();
  const { machine, live } = props;
  const entry = live.machines.find((candidate) => candidate.id === machine.id);
  const rows = localModelRows(entry);
  if (rows.length === 0) return null;
  const blockers = gpuBlockers(entry);
  const owner = props.online ? gpuOwnerView(entry) : undefined;
  return (
    <section aria-label={gt("Local models")} className="space-y-2 border-l border-border/60 pl-3">
      <div className="flex min-h-6 items-center gap-2 text-xs">
        <span className="flex-1 text-sm">
          <T>Local models</T>
        </span>
        {owner ? <GpuOwnerText owner={owner} /> : null}
      </div>
      {props.online && blockers.length > 0 ? (
        <p className="text-xs text-muted-foreground">
          {gt("{vms} has the GPU. Shut it down to start a model.", {
            vms: blockers.join(", "),
          })}
        </p>
      ) : null}
      <ul className="space-y-2">
        {rows.map((model) => (
          <ModelRow
            key={model.id}
            model={model}
            machine={machine}
            live={live}
            online={props.online}
            blocked={blockers.length > 0}
          />
        ))}
      </ul>
    </section>
  );
}

function GpuOwnerText(props: { readonly owner: GpuOwnerView }) {
  const gt = useGT();
  const { owner } = props;
  const text =
    owner.kind === "vm"
      ? gt("GPU in {vm}", { vm: owner.label })
      : owner.kind === "detached"
        ? gt("GPU detached (vfio-pci)")
        : owner.driver === undefined
          ? gt("GPU on the host")
          : gt("GPU on the host ({driver})", { driver: owner.driver });
  return <span className="truncate text-muted-foreground">{text}</span>;
}

function ModelRow(props: {
  readonly model: LocalModelRow;
  readonly machine: MachineConfig;
  readonly live: LiveMachines;
  readonly online: boolean;
  readonly blocked: boolean;
}) {
  const gt = useGT();
  const { model, machine, live } = props;
  const busy = live.busy.has(`${machine.id}#${model.id}`);
  const changing = model.state === "starting" || model.state === "stopping";
  const on = model.state === "ready" || model.state === "starting";
  return (
    <li className="space-y-1">
      <div className="flex min-h-6 items-center gap-2 text-xs">
        <span className="min-w-0 flex-1 truncate text-sm">{model.label}</span>
        {busy && !changing ? <Spinner size="xs" /> : null}
        {props.online ? <ModelStateText state={model.state} /> : null}
        {props.online ? (
          <Button
            size="xs"
            variant="outline"
            disabled={busy || model.state === "stopping" || (!on && props.blocked)}
            title={
              !on && props.blocked
                ? gt("A VM that needs the GPU is running. Shut it down first.")
                : undefined
            }
            onClick={() => live.powerModel(machine.id, model, on ? "stop" : "start")}
          >
            {on
              ? gt("Stop", { $context: "verb, stops a local AI model" })
              : gt("Start", { $context: "verb, starts a local AI model" })}
          </Button>
        ) : null}
      </div>
      {props.online && model.state === "ready" ? (
        <p className="truncate font-mono text-xs text-muted-foreground">
          {gt("{endpoint} on {machine}", {
            endpoint: `http://127.0.0.1:${model.port}/v1`,
            machine: machine.label,
          })}
        </p>
      ) : null}
      {model.failure !== undefined && !changing ? (
        <p className="break-words text-xs text-destructive">{model.failure}</p>
      ) : null}
    </li>
  );
}

function ModelStateText(props: { readonly state: LocalModelState }) {
  const gt = useGT();
  const label = {
    ready: gt("Ready", { $context: "local AI model state" }),
    starting: gt("Starting", { $context: "local AI model state" }),
    stopping: gt("Stopping", { $context: "local AI model state" }),
    stopped: gt("Stopped", { $context: "local AI model state" }),
  }[props.state];
  return (
    <span className="inline-flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
      {props.state === "starting" || props.state === "stopping" ? (
        <Spinner size="xs" aria-hidden role="presentation" />
      ) : (
        <span
          aria-hidden
          className={cn(
            "size-1.5 rounded-full",
            props.state === "ready" ? "bg-success" : "bg-muted-foreground/50",
          )}
        />
      )}
      {label}
    </span>
  );
}
