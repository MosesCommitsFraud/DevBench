import type { MachineConfig } from "@devbench/contracts";
import { describe, expect, it } from "vite-plus/test";

import { workOnFromValue, workOnOptions, workOnValue } from "./workOn.logic";

const machine: MachineConfig = {
  id: "server",
  label: "Server",
  ssh: { target: "admin@192.0.2.10" },
  vms: [
    { id: "win", label: "Windows", domain: "win11", guest: { os: "windows" } },
    { id: "bare", label: "Bare", domain: "bare" },
  ],
  agentAccess: { see: true, exec: true, power: false, control: false },
};
const labels = { local: "This computer", gone: "Removed machine" };

describe("where a thread works", () => {
  it("keeps a choice through its select value", () => {
    for (const choice of [
      null,
      { machineId: "server" },
      { machineId: "server", vmId: "win" },
    ] as const) {
      expect(workOnFromValue(workOnValue(choice))).toEqual(choice);
    }
  });

  it("offers a VM only with guest access, and nothing where agents may not run commands", () => {
    const blocked = (agentExec: boolean) =>
      workOnOptions(
        [{ ...machine, agentAccess: { ...machine.agentAccess, exec: agentExec } }],
        null,
        labels,
      ).map((option) => [option.value, option.blocked]);
    expect(blocked(true)).toEqual([
      ["local", null],
      ["server", null],
      ["server/win", null],
      ["server/bare", "guest"],
    ]);
    expect(
      blocked(false)
        .slice(1)
        .every(([, reason]) => reason === "agents"),
    ).toBe(true);
  });

  it("names the machine a VM runs on", () => {
    expect(workOnOptions([machine], null, labels).map((option) => option.path)).toEqual([
      "This computer",
      "Server",
      "Server › Windows",
      "Server › Bare",
    ]);
  });

  it("still shows a choice whose machine was removed", () => {
    expect(workOnOptions([], { machineId: "server" }, labels).at(-1)).toMatchObject({
      value: "server",
      label: "Removed machine",
    });
  });
});
