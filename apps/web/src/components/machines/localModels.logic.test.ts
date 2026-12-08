import type { MachineListEntry, MachineStatus } from "@devbench/contracts";
import { describe, expect, it } from "vite-plus/test";

import { gpuBlockers, gpuOwnerView, localModelRows, modelsStoppedByVm } from "./localModels.logic";

const entry = (
  vmState: MachineStatus["vms"][number]["state"],
  options: { readonly ready?: string; readonly starting?: string } = {},
): MachineListEntry => ({
  id: "server",
  label: "Server",
  wakeOnLan: false,
  display: false,
  agentAccess: { see: false, exec: false, power: false, control: false },
  vms: [{ id: "win", label: "Windows", domain: "win11", display: false }],
  localModels: [
    { id: "small", label: "Small", port: 8080 },
    {
      id: "big",
      label: "Big",
      port: 8080,
      ...(options.starting === "big" ? { activity: "starting" as const } : {}),
      failure: "It exited with code 2.",
    },
  ],
  status: {
    machineId: "server",
    checkedAt: 0,
    reachability: "online",
    vms: [{ domain: "win11", vmId: "win", label: "Windows", state: vmState, usesGpu: true }],
    sharedGpus: [
      {
        address: "0000:01:00.0",
        name: "GPU",
        driver: vmState === "running" ? "vfio-pci" : "nvidia",
        ...(vmState === "running" ? { domain: "win11" } : {}),
      },
    ],
    localModels: [
      { id: "small", ready: options.ready === "small" },
      { id: "big", ready: false },
    ],
  },
});

describe("local models", () => {
  it("shows a model ready, starting or stopped, with its last failure", () => {
    expect(localModelRows(entry("shut-off", { ready: "small", starting: "big" }))).toEqual([
      { id: "small", label: "Small", port: 8080, state: "ready" },
      {
        id: "big",
        label: "Big",
        port: 8080,
        state: "starting",
        failure: "It exited with code 2.",
      },
    ]);
  });

  it("blocks models while a VM holds the GPU and names who has it", () => {
    expect(gpuBlockers(entry("running"))).toEqual(["Windows"]);
    expect(gpuOwnerView(entry("running"))).toEqual({ kind: "vm", label: "Windows" });
    expect(gpuBlockers(entry("shut-off"))).toEqual([]);
    expect(gpuOwnerView(entry("shut-off"))).toEqual({ kind: "host", driver: "nvidia" });
  });

  it("names the models a GPU VM stops when it starts", () => {
    expect(modelsStoppedByVm(entry("shut-off", { ready: "small" }), "win")).toEqual(["Small"]);
    expect(modelsStoppedByVm(entry("shut-off", { starting: "big" }), "win")).toEqual(["Big"]);
    expect(modelsStoppedByVm(entry("shut-off"), "win")).toEqual([]);
  });
});
