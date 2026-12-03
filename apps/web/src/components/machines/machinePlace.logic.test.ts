import type { MachineConfig } from "@devbench/contracts";
import { describe, expect, it } from "vite-plus/test";

import { machinePlace } from "./machinePlace.logic";

const machines: ReadonlyArray<MachineConfig> = [
  {
    id: "server",
    label: "Server",
    ssh: { target: "server" },
    vms: [{ id: "win", label: "Windows", domain: "win11", guest: { os: "windows" } }],
    agentAccess: { see: true, exec: true, power: false, control: false },
  },
];

describe("machinePlace", () => {
  it("names the machine and the VM on it, by id or by label", () => {
    expect(machinePlace(machines, { machineId: "SERVER" })).toEqual({
      kind: "machine",
      label: "Server",
    });
    expect(machinePlace(machines, { machineId: "server", vmId: "windows" })).toEqual({
      kind: "windows",
      label: "Server › Windows",
    });
  });

  it("keeps the agent's names for what is no longer in settings", () => {
    expect(machinePlace([], { machineId: "old", vmId: "gone" })).toEqual({
      kind: "vm",
      label: "old › gone",
    });
  });
});
