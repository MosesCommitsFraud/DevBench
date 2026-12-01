import { WS_METHODS } from "@devbench/contracts";
import {
  createAtomCommandScheduler,
  createEnvironmentRpcCommand,
  createEnvironmentRpcQueryAtomFamily,
} from "@devbench/client-runtime/state/runtime";

import { connectionAtomRuntime } from "../connection/runtime";

const scheduler = createAtomCommandScheduler();
// One power action per machine at a time; different machines do not wait on each other.
const perMachine = {
  mode: "serial" as const,
  key: ({
    environmentId,
    input,
  }: {
    environmentId: string;
    input: { readonly machineId: string };
  }) => JSON.stringify([environmentId, input.machineId]),
};

/** Configured machines with the last status the server read; `machines.status` refreshes one. */
export const machineList = createEnvironmentRpcQueryAtomFamily(connectionAtomRuntime, {
  label: "environment-data:machines:list",
  tag: WS_METHODS.machinesList,
  staleTimeMs: 10_000,
  idleTtlMs: 5 * 60_000,
});

export const machineEnvironment = {
  status: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "environment-data:machines:status",
    tag: WS_METHODS.machinesStatus,
  }),
  wake: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "environment-data:machines:wake",
    tag: WS_METHODS.machinesWake,
    scheduler,
    concurrency: perMachine,
  }),
  vmAction: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "environment-data:machines:vm-action",
    tag: WS_METHODS.machinesVmAction,
    scheduler,
    concurrency: perMachine,
  }),
  testConnection: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "environment-data:machines:test-connection",
    tag: WS_METHODS.machinesTestConnection,
  }),
};
